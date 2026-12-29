//! Read-only operations on saved files and snippets. Reuse the current
//! viewport and run decoding and computation on a worker.
mod diff;
pub(in crate::ui) mod json;
use super::*;
use crate::store::{links::Target, Store};
use std::sync::{Arc, Mutex, OnceLock};

type ResultSlot = Arc<OnceLock<Result<Output, String>>>;

enum Output {
    Json(json::Json),
    Diff(diff::Diff),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Json,
    Compare,
}

pub(crate) struct Dialog {
    source: Target,
    mode: Mode,
    other: Option<Target>,
    query: String,
    focus: bool,
    candidates: Vec<Target>,
    only_changes: bool,
    result: ResultSlot,
}

fn request_id() -> Id {
    Id::new("code-tools-request")
}

pub(in crate::ui) fn buttons(ui: &mut Ui, target: Target) {
    let c = palette(ui.ctx());
    if small_tool(
        ui,
        icon::BRACKETS_CURLY,
        "Форматировать JSON и скопировать результат",
        c.muted,
    )
    .clicked()
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(request_id(), Some((target, Mode::Json))));
    }
    if small_tool(
        ui,
        icon::GIT_DIFF,
        "Сравнить с файлом или сниппетом",
        c.muted,
    )
    .clicked()
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(request_id(), Some((target, Mode::Compare))));
    }
}

fn clipped(line: &str) -> std::borrow::Cow<'_, str> {
    if line.len() <= 64 * 1024 {
        return line.into();
    }
    let mut end = 64 * 1024;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…  [строка сокращена]", &line[..end]).into()
}

fn run(ctx: &Context, db: &Arc<Mutex<Store>>, source: Target, other: Option<Target>) -> ResultSlot {
    let result = ResultSlot::default();
    let reply = result.clone();
    let ctx = ctx.clone();
    let db = db.clone();
    let worker = std::thread::Builder::new()
        .name("stash-code-tools".into())
        .spawn(move || {
            let render = || -> anyhow::Result<_> {
                let (first, second) = {
                    let db = db.lock().unwrap();
                    (
                        db.code_source(source)?,
                        other.map(|target| db.code_source(target)).transpose()?,
                    )
                };
                let original = first.read()?;
                if let Some(second) = second {
                    diff::compare(&original, &second.read()?).map(Output::Diff)
                } else {
                    json::pretty(&original).map(Output::Json)
                }
            };
            let _ = reply.set(render().map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    if let Err(e) = worker {
        let _ = result.set(Err(e.to_string()));
    }
    result
}

pub(in crate::ui) fn show(app: &mut App, ctx: &Context) {
    let source = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Option<(Target, Mode)>>(request_id())
            .take()
    });
    if app.moving() || app.confirm.is_some() || app.settings.open {
        app.file_browser.dialog = None;
        return;
    }
    if let Some((source, mode)) = source {
        app.file_browser.dialog = Some(Dialog {
            source,
            mode,
            other: None,
            candidates: Vec::new(),
            query: String::new(),
            focus: true,
            only_changes: false,
            result: if mode == Mode::Json {
                run(ctx, &app.db, source, None)
            } else {
                ResultSlot::default()
            },
        });
    }
    let Some(dialog) = &mut app.file_browser.dialog else {
        return;
    };
    let c = palette(ctx);
    let mut close = false;
    let response = Modal::new(Id::new("code-tools")).show(ctx, |ui| {
        let size = (ctx.screen_rect().size() - vec2(80., 90.))
            .min(vec2(920., 760.))
            .max(vec2(300., 180.));
        ui.set_width(size.x);
        ui.set_height(size.y);
        ui.horizontal(|ui| {
            let heading = if dialog.mode == Mode::Json {
                "JSON"
            } else {
                "Сравнение"
            };
            ui.label(bold(heading, 18.).color(c.ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = tool(ui, icon::X, "Закрыть  (Esc)", c.muted).clicked();
                if let Some(item) = app.links.get(dialog.source) {
                    ui.add(Label::new(small(&item.label).color(c.muted)).truncate());
                }
            });
        });
        ui.separator();
        if dialog.mode == Mode::Compare {
            if let Some(other) = dialog.other {
                ui.horizontal(|ui| {
                    if compact_button(ui, "Другой…").clicked() {
                        dialog.other = None;
                        dialog.focus = true;
                        dialog.result = ResultSlot::default();
                    }
                    if let Some(item) = app.links.get(other) {
                        ui.add(Label::new(format!("→  {}", item.label)).truncate());
                    }
                });
            } else {
                if let Some(next) = dialog.choose(ui, &app.links, c) {
                    dialog.other = Some(next);
                    dialog.result = run(ctx, &app.db, dialog.source, Some(next));
                }
                return;
            }
        }
        match dialog.result.get() {
            None => {
                ui.spinner();
            }
            Some(Err(message)) => {
                ui.colored_label(c.red, message);
            }
            Some(Ok(Output::Json(json))) => json.show(ui, c),
            Some(Ok(Output::Diff(diff))) => diff.show(ui, c, &mut dialog.only_changes),
        }
    });
    if response.should_close() || close {
        app.file_browser.dialog = None;
    }
}

impl Dialog {
    fn choose(
        &mut self,
        ui: &mut Ui,
        catalog: &crate::store::links::Links,
        c: Palette,
    ) -> Option<Target> {
        let field = ui.add(
            TextEdit::singleline(&mut self.query)
                .hint_text("Найти второй файл или сниппет")
                .desired_width(f32::INFINITY),
        );
        if self.focus || field.changed() {
            self.focus = false;
            field.request_focus();
            let query = self.query.trim().to_lowercase();
            self.candidates = catalog
                .items()
                .iter()
                .filter(|item| {
                    if item.target == self.source {
                        return false;
                    }
                    let ok = match item.target {
                        Target::File(..) => {
                            !crate::store::is_image(&item.title)
                                && !preview::is_binary_format(&crate::store::file_format(
                                    &item.title,
                                ))
                        }
                        Target::Snippet(_) => true,
                        _ => false,
                    };
                    ok && (query.is_empty()
                        || item.label.to_lowercase().contains(&query)
                        || item.context.to_lowercase().contains(&query))
                })
                .map(|i| i.target)
                .collect();
        }
        if self.candidates.is_empty() {
            ui.label(small("Нет подходящих файлов или сниппетов").color(c.muted));
            return None;
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let mut selected = if enter {
            self.candidates.first().copied()
        } else {
            None
        };
        ScrollArea::vertical()
            .id_salt("diff-choices")
            .auto_shrink([false, false])
            .show_rows(ui, 30., self.candidates.len(), |ui, range| {
                for i in range {
                    let target = self.candidates[i];
                    let Some(item) = catalog.get(target) else {
                        continue;
                    };
                    let title = format!("{}   {}", links::kind(target).0, item.label);
                    if ui
                        .add_sized([ui.available_width(), 30.], Button::new(title).truncate())
                        .on_hover_text(&item.context)
                        .clicked()
                    {
                        selected = Some(target);
                    }
                }
            });
        selected
    }
}
