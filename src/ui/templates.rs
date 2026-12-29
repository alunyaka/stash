//! A template is filled in memory, completely separate from the editor draft.
mod expand;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Destination {
    Copy,
    Paste,
    Draft,
}

pub(crate) struct Form {
    pub(super) destination: Destination,
    title: String,
    source: String,
    fields: Vec<(String, String)>,
    fresh: bool,
    error: Option<&'static str>,
}

pub(super) enum Prepared {
    Ready(String),
    Ask(Form),
}

pub(super) enum Outcome {
    Cancel,
    Wait,
    Submit(String),
}

impl Form {
    pub(super) fn prepare(
        source: &str,
        title: &str,
        destination: Destination,
    ) -> Result<Prepared, &'static str> {
        let fields = expand::fields(source)?;
        if fields.is_empty() {
            return expand::fill(source, &fields).map(Prepared::Ready);
        }
        Ok(Prepared::Ask(Self {
            destination,
            source: source.to_owned(),
            title: title.to_owned(),
            fields,
            fresh: true,
            error: None,
        }))
    }

    pub(super) fn popup_height(&self) -> f32 {
        // Leave the actions and a validation message outside the scroll area.
        175. + (self.fields.len() as f32 * 56.).clamp(70., 220.)
    }

    pub(super) fn draw(&mut self, ui: &mut Ui) -> Outcome {
        let colors = palette(ui.ctx());
        let mut submit = ui.input_mut(|i| {
            let enter = i.events.iter().find_map(|e| match e {
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } => Some((*modifiers, *repeat)),
                _ => None,
            });
            if let Some((modifiers, _)) = enter {
                i.consume_key(modifiers, Key::Enter);
            }
            enter == Some((Modifiers::NONE, false))
        });
        ui.spacing_mut().item_spacing.y = 7.;
        ui.label(bold("Значения шаблона", 19.));
        if !self.title.is_empty() {
            ui.add(Label::new(small(&self.title).color(colors.muted)).truncate());
        }
        ui.separator();
        let fresh = std::mem::take(&mut self.fresh);
        ScrollArea::vertical()
            .id_salt("template-fields")
            .max_height((ui.ctx().screen_rect().height() - 175.).clamp(70., 300.))
            .show(ui, |ui| {
                for (i, (name, value)) in self.fields.iter_mut().enumerate() {
                    let id = Id::new(("template-field", ui.ctx().viewport_id(), i));
                    if fresh {
                        // Undo in a new form must never recover a previous value.
                        text_edit::TextEditState::default().store(ui.ctx(), id);
                        if i == 0 && ui.ctx().viewport_id() != ViewportId::ROOT {
                            // Accept typing in the first frame of the quick popup.
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                    }
                    ui.add(Label::new(small(&*name).color(colors.muted)).truncate());
                    let edit = ui.add(
                        TextEdit::singleline(value)
                            .id(id)
                            .desired_width(f32::INFINITY),
                    );
                    if fresh && i == 0 {
                        edit.request_focus();
                    }
                    if edit.gained_focus() {
                        edit.scroll_to_me(None);
                    }
                    if edit.changed() {
                        self.error = None;
                    }
                }
            });
        if let Some(message) = self.error {
            ui.colored_label(colors.red, message);
        }
        let mut cancel = false;
        ui.horizontal(|ui| {
            let caption = match self.destination {
                Destination::Copy => "Скопировать",
                Destination::Paste => "Вставить",
                Destination::Draft => "Вставить в запись",
            };
            submit |= primary(ui, caption).clicked();
            cancel = button(ui, "Отмена").clicked();
            if ui.available_width() > 110. {
                ui.label(small("Tab · Enter · Esc").color(colors.muted));
            }
        });
        if cancel {
            return Outcome::Cancel;
        }
        if submit {
            match expand::fill(&self.source, &self.fields) {
                Ok(value) => return Outcome::Submit(value),
                Err(message) => {
                    self.error = Some(message);
                    if let Some(i) = self.fields.iter().position(|(_, v)| v.is_empty()) {
                        let id = Id::new(("template-field", ui.ctx().viewport_id(), i));
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                }
            }
        }
        Outcome::Wait
    }
}

pub(super) fn reader(app: &mut App, ctx: &Context, enabled: bool, apply: bool) {
    let Some(entry) = app.rows.get_mut(app.selected) else {
        return;
    };
    if enabled != entry.template {
        let result = app.db.lock().unwrap().set_template(entry.id, enabled);
        if let Err(e) = result {
            app.error(e);
            return;
        }
        entry.template = enabled;
        app.finder.invalidate();
    }
    if enabled && apply {
        let result = app.db.lock().unwrap().load_body(entry);
        if let Err(e) = result {
            app.error(e);
            return;
        }
        let prepared = Form::prepare(&entry.body, &entry.snippet_title, Destination::Copy);
        dispatch(app, ctx, prepared, Destination::Copy);
    }
}

pub(super) fn insert(
    app: &mut App,
    ctx: &Context,
    target: crate::store::links::Target,
    text: String,
) {
    use crate::store::links::Target;
    if let Target::Snippet(id) = target {
        let result = app.db.lock().unwrap().template_enabled(id);
        match result {
            Ok(true) => {
                let title = app.links.get(target).map_or("", |item| item.label.as_str());
                let prepared = Form::prepare(&text, title, Destination::Draft);
                dispatch(app, ctx, prepared, Destination::Draft);
                return;
            }
            Err(e) => {
                app.error(e);
                return;
            }
            Ok(false) => {}
        }
    }
    finish(app, ctx, Destination::Draft, text);
}

fn dispatch(
    app: &mut App,
    ctx: &Context,
    result: Result<Prepared, &'static str>,
    destination: Destination,
) {
    match result {
        Ok(Prepared::Ask(form)) => app.template_form = Some(form),
        Ok(Prepared::Ready(text)) => finish(app, ctx, destination, text),
        Err(message) => app.error(message),
    }
    ctx.request_repaint();
}

fn finish(app: &mut App, ctx: &Context, destination: Destination, text: String) {
    if destination == Destination::Draft {
        let id = Id::new(if app.editing() { "edit-body" } else { "draft" });
        suggest::insert_at(ctx, id, &mut app.active_draft().body, &text);
        app.draft_changed();
    } else {
        ctx.copy_text(text);
        app.say("Текст скопирован");
    }
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    let Some(mut form) = app.template_form.take() else {
        return;
    };
    if app.moving()
        || app.settings.open
        || app.confirm.is_some()
        || (form.destination == Destination::Draft && app.page != Page::Compose)
    {
        return;
    }
    let modal = Modal::new(Id::new("snippet-template"))
        .frame(border(palette(ctx)).corner_radius(17).inner_margin(14))
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 70.).clamp(250., 460.));
            form.draw(ui)
        });
    let outcome = if modal.should_close() {
        Outcome::Cancel
    } else {
        modal.inner
    };
    match outcome {
        Outcome::Cancel => {
            if form.destination == Destination::Draft {
                app.focus = true;
            }
        }
        Outcome::Wait => app.template_form = Some(form),
        Outcome::Submit(value) => finish(app, ctx, form.destination, value),
    }
}
