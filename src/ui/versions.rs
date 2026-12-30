use super::*;
use stash::store::Version;

pub(crate) struct History {
    entry: i64,
    versions: Vec<(i64, i64)>,
    index: usize,
    preview: Option<Version>,
}

impl App {
    pub(crate) fn show_versions(&mut self) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let entry = row.id;
        let result = self.db.lock().unwrap().versions(entry);
        match result {
            Ok(versions) if versions.is_empty() => {
                self.say("Для этой записи пока нет предыдущих версий")
            }
            Ok(versions) => {
                self.history = Some(History {
                    entry,
                    versions,
                    index: 0,
                    preview: None,
                })
            }
            Err(err) => self.error(err),
        }
    }
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    let Some(mut history) = app.history.take() else {
        return;
    };
    if !matches!(app.page, Page::List | Page::Detail) && !app.task_in_reader()
        || app.rows.get(app.selected).map(|r| r.id) != Some(history.entry)
        || app.moving()
    {
        return;
    }
    let c = palette(ctx);
    let mut close = false;
    let mut use_version = false;
    let modal = Modal::new(Id::new("versions"))
        .frame(border(c).corner_radius(16).inner_margin(18))
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 72.).clamp(280., 640.));
            ui.horizontal(|ui| {
                ui.label(bold("История изменений", 20.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = tool(ui, icon::X, "Закрыть", c.muted).clicked()
                });
            });
            let index = history.index;
            let label = |i: usize| {
                format!(
                    "{}  ·  {}",
                    history.versions.len() - i,
                    list::date(history.versions[i].1)
                )
            };
            ComboBox::from_id_salt("prior-version")
                .selected_text(label(index))
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for i in 0..history.versions.len() {
                        ui.selectable_value(&mut history.index, i, label(i));
                    }
                });
            if index != history.index || history.preview.is_none() {
                let result = app
                    .db
                    .lock()
                    .unwrap()
                    .version(history.entry, history.versions[history.index].0);
                match result {
                    Ok(value) => history.preview = Some(value),
                    Err(err) => {
                        close = true;
                        app.error(err);
                        return;
                    }
                }
            }
            let Some(v) = &history.preview else {
                return;
            };
            ScrollArea::vertical()
                .id_salt(("version", history.index))
                .max_height((ctx.screen_rect().height() - 270.).clamp(74., 370.))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if !v.title.is_empty() {
                        ui.label(bold(&v.title, 17.));
                    }
                    if !v.tags.is_empty() {
                        ui.colored_label(c.accent, &v.tags);
                    }
                    ui.add(Label::new(&v.body).wrap().selectable(true));
                });
            ui.separator();
            ui.label(small(
                "В редактор попадут текст, название и теги. Вложения останутся текущими.",
            ));
            ui.horizontal_wrapped(|ui| {
                use_version = button(ui, "Открыть в редакторе").clicked();
                if button(ui, "Скопировать текст").clicked() {
                    ctx.copy_text(v.body.clone());
                }
            });
        });
    if use_version {
        if let Some(v) = history.preview {
            app.edit_selected();
            if let Some(edit) = &mut app.edit {
                edit.draft.body = v.body;
                edit.draft.snippet_title = v.title;
                edit.tags = v.tags;
            }
        }
    } else if !close && !modal.should_close() {
        app.history = Some(history);
    }
}
