//! Read-only operations on saved files and snippets. Reuse the current
//! viewport and run decoding and computation on a worker.
mod json;
use super::*;
use crate::store::{links::Target, Store};
use std::sync::{Arc, Mutex, OnceLock};

type ResultSlot = Arc<OnceLock<Result<json::Json, String>>>;

pub(crate) struct Dialog {
    source: Target,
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
            .data_mut(|d| d.insert_temp(request_id(), Some(target)));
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

fn run(ctx: &Context, db: &Arc<Mutex<Store>>, source: Target) -> ResultSlot {
    let result = ResultSlot::default();
    let reply = result.clone();
    let ctx = ctx.clone();
    let db = db.clone();
    let worker = std::thread::Builder::new()
        .name("stash-code-tools".into())
        .spawn(move || {
            let render = || -> anyhow::Result<_> {
                let data = db.lock().unwrap().code_source(source)?;
                json::pretty(&data.read()?)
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
        d.get_temp_mut_or_default::<Option<Target>>(request_id())
            .take()
    });
    if app.moving() || app.confirm.is_some() || app.settings.open {
        app.file_browser.dialog = None;
        return;
    }
    if let Some(source) = source {
        app.file_browser.dialog = Some(Dialog {
            source,
            result: run(ctx, &app.db, source),
        });
    }
    let Some(dialog) = &app.file_browser.dialog else {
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
            ui.label(bold("JSON", 18.).color(c.ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = tool(ui, icon::X, "Закрыть  (Esc)", c.muted).clicked();
                if let Some(item) = app.links.get(dialog.source) {
                    ui.add(Label::new(small(&item.label).color(c.muted)).truncate());
                }
            });
        });
        ui.separator();
        match dialog.result.get() {
            None => {
                ui.spinner();
            }
            Some(Err(message)) => {
                ui.colored_label(c.red, message);
            }
            Some(Ok(json)) => json.show(ui, c),
        }
    });
    if response.should_close() || close {
        app.file_browser.dialog = None;
    }
}
