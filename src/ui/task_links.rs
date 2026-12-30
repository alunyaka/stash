//! Use the same qualified [[titles]] and file/line links as the notebook.
use super::*;
use crate::store::{links::Target, tasks::Task, Entry};

pub(super) fn field(ui: &mut Ui, text: &mut String, id: Id, multiline: bool) -> Response {
    suggest::field(ui, id, text, suggest::Source::TaskTitle, &[], |ui, text| {
        let edit = if multiline {
            TextEdit::multiline(text)
                .desired_rows(2)
                .hint_text("Описание или [[ссылка на заметку или файл]]")
                .font(FontId::proportional(14.))
        } else {
            TextEdit::singleline(text)
                .hint_text("Название задачи")
                .font(bold_font(16.))
        };
        edit.id(id)
            .frame(false)
            .desired_width(f32::INFINITY)
            .show(ui)
    })
}

pub(super) fn paragraph(ui: &mut Ui, text: &str, c: Palette) -> bool {
    let mut clicked = false;
    let mut start = 0;
    let mut offset = 0;
    let mut fenced = false;
    let draw = |ui: &mut Ui, part: &str| {
        rich(
            ui,
            part,
            FontId::proportional(14.5),
            theme::mix(c.ink, c.muted, 65),
            c.accent,
        )
    };
    if !text.contains("# ") {
        return draw(ui, text);
    }
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
        }
        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        if !fenced && (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
            clicked |= draw(ui, &text[start..offset]);
            start = offset + line.len();
            ui.add_space(4.);
            clicked |= rich(
                ui,
                line[hashes..].trim_start(),
                bold_font(15.),
                c.ink,
                c.accent,
            );
        }
        offset += line.len();
    }
    clicked | draw(ui, &text[start..])
}

pub(super) fn title(ui: &mut Ui, text: &str, c: Palette) -> bool {
    rich(ui, text, bold_font(16.), c.ink, c.accent)
}

fn rich(ui: &mut Ui, text: &str, font: FontId, ink: Color32, accent: Color32) -> bool {
    let text = text.trim_matches(['\r', '\n']);
    if text.is_empty() {
        return false;
    }
    let mut edit = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        links::parts(text, |part, label| {
            let mut value = RichText::new(part).font(font.clone()).color(ink);
            if label.is_some() {
                value = value.color(accent).underline();
            }
            let r = ui.add(
                Label::new(value)
                    .sense(Sense::click())
                    .wrap()
                    .selectable(false),
            );
            if let Some(label) = label {
                links::inline(r, label);
            } else {
                edit |= r.on_hover_cursor(CursorIcon::Text).clicked();
            }
        });
    });
    edit
}

pub(super) fn show(app: &mut App, ui: &mut Ui, task: &Task, entry: &Entry, primary: bool) -> bool {
    let source = Target::Task(task.entry_id, task.marker);
    let c = tasks::palette(ui.ctx());
    let mut edit_tags = false;
    let mut go = None;
    let mut parent = None;
    let parents = app.task_sources(task.entry_id);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12., 4.);
        for (id, title) in &parents {
            if ui
                .link(format!("{}  {title}", icon::NOTE))
                .on_hover_text("К задаче в заметке")
                .clicked()
            {
                parent = Some(*id);
            }
        }
        if primary {
            for (index, file) in entry.files.iter().enumerate() {
                let r = ui
                    .add(
                        Label::new(
                            RichText::new(format!("{}  {}", icon::PAPERCLIP, file.name))
                                .color(c.accent),
                        )
                        .truncate()
                        .sense(attachment::file_sense()),
                    )
                    .on_hover_text(attachment::hint(&file.name))
                    .on_hover_cursor(CursorIcon::PointingHand);
                attachment::drag(&r, file);
                if r.clicked() {
                    go = Some(Target::File(entry.id, index));
                }
            }
        }
        if small_tool(
            ui,
            icon::LINK,
            "Связать с заметкой, файлом или задачей",
            c.muted,
        )
        .clicked()
        {
            links::show(ui.ctx(), source);
        }
        #[cfg(windows)]
        if primary && small_tool(ui, icon::PAPERCLIP, "Прикрепить файлы", c.muted).clicked()
        {
            app.attach_task_files(ui.ctx(), task.entry_id);
        }
        edit_tags = small_tool(ui, icon::TAG, "Изменить теги задачи", c.muted).clicked();
    });
    links::related(ui, &app.links, source, 5);
    if let Some(target) = go {
        app.follow_link(Some(source), target);
    } else if let Some(id) = parent {
        app.open_task_source(task.entry_id, id);
    }
    edit_tags
}
