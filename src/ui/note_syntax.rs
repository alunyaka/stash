//! Whole-note formatting is metadata. The reader, editor, search and clipboard share the same text.
use super::*;
use crate::store::SYNTAXES;

pub(super) fn label(syntax: &str) -> &'static str {
    SYNTAXES
        .iter()
        .find(|(key, _)| *key == syntax)
        .map_or("Код", |(_, title)| title)
}

pub(super) fn picker(ui: &mut Ui, syntax: &mut Option<String>, compact: bool) -> bool {
    let c = palette(ui.ctx());
    let title = syntax.as_deref().map_or("Markdown", label);
    let hint = format!("Синтаксис всей заметки · {title}");
    let button = if compact {
        tool(
            ui,
            icon::BRACKETS_CURLY,
            &hint,
            if syntax.is_some() { c.accent } else { c.muted },
        )
    } else {
        compact_button(
            ui,
            format!("{}  {title}  {}", icon::BRACKETS_CURLY, icon::CARET_DOWN),
        )
        .on_hover_text(hint)
    };
    let id = button.id.with("syntax");
    if button.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let screen = ui.ctx().screen_rect();
    let side = if button.rect.center().y > screen.center().y {
        AboveOrBelow::Above
    } else {
        AboveOrBelow::Below
    };
    let mut changed = false;
    popup_above_or_below_widget(
        ui,
        id,
        &button,
        side,
        PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            let short = screen.height() < 320.;
            let row_height = if short { 20. } else { 26. };
            ui.set_width(288.);
            ui.spacing_mut().item_spacing = vec2(6., if short { 0. } else { 2. });
            ui.spacing_mut().interact_size.y = row_height;
            ui.spacing_mut().button_padding.y = 1.;
            if !short {
                ui.label(small("Синтаксис заметки").color(c.muted));
                ui.separator();
            }
            let rows = (SYNTAXES.len() + 1).div_ceil(2);
            for row in 0..rows {
                ui.horizontal(|ui| {
                    for index in [row, row + rows] {
                        let (key, name) = if index == 0 {
                            (None, "Markdown")
                        } else if let Some(&(key, name)) = SYNTAXES.get(index - 1) {
                            (Some(key), name)
                        } else {
                            continue;
                        };
                        let active = syntax.as_deref() == key;
                        if ui
                            .add_sized([141., row_height], SelectableLabel::new(active, name))
                            .clicked()
                        {
                            changed = !active;
                            *syntax = key.map(str::to_owned);
                            ui.memory_mut(|m| m.close_popup());
                        }
                    }
                });
            }
        },
    );
    changed
}

fn highlight(text: &str, syntax: &str, c: &Palette, font: FontId) -> text::LayoutJob {
    let lang = if syntax == "auto" {
        markdown::syntax::label("", text)
    } else {
        syntax
    };
    markdown::syntax::highlight(lang, text, c, font)
}

pub(super) fn editor(
    ui: &mut Ui,
    id: Id,
    body: &mut String,
    syntax: &str,
    height: f32,
) -> Response {
    let colors = palette(ui.ctx());
    let editor = TextEdit::multiline(body)
        .id(id)
        .frame(false)
        .desired_width(f32::INFINITY)
        .min_size(vec2(ui.available_width(), height))
        .desired_rows(3);
    if syntax == "text" {
        return editor
            .font(fonts::note(ui.ctx(), 16., false))
            .hint_text(RichText::new("Введите текст…").color(colors.muted))
            .show(ui)
            .response;
    }
    let font = fonts::code(ui.ctx(), 14.);
    let mut layouter = |ui: &Ui, text: &str, width: f32| {
        let mut job = highlight(text, syntax, &colors, font.clone());
        job.wrap.max_width = width;
        ui.fonts(|f| f.layout_job(job))
    };
    editor
        .code_editor()
        .font(font.clone())
        .layouter(&mut layouter)
        .hint_text(RichText::new("Вставьте код без разметки…").color(colors.muted))
        .show(ui)
        .response
}

pub(super) fn read(ui: &mut Ui, text: &str, syntax: &str) {
    let c = palette(ui.ctx());
    if syntax == "text" {
        ui.add(
            Label::new(RichText::new(text).font(fonts::note(ui.ctx(), 16., false)))
                .wrap()
                .selectable(true),
        );
        return;
    }
    let job = highlight(text, syntax, &c, fonts::code(ui.ctx(), 14.));
    Frame::new()
        .fill(c.pale)
        .stroke(Stroke::new(1_f32, c.line))
        .corner_radius(10)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let title = if syntax == "auto" {
                markdown::syntax::label("", text)
            } else {
                label(syntax)
            };
            ui.label(bold(title, 13.).color(c.muted));
            ui.add_space(4.);
            ScrollArea::horizontal()
                .id_salt("whole-note")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(Label::new(job).extend().selectable(true));
                });
        });
}
