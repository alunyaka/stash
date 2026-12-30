//! The title, language and line numbers are chrome, never part of the source.
use super::*;
use crate::store::SYNTAXES;
use stash::snippets;

fn language(ui: &mut Ui, syntax: &str, tags: &mut String) -> bool {
    let mut changed = false;
    let c = palette(ui.ctx());
    ui.label(
        RichText::new(icon::CODE)
            .size(19.)
            .color(crate::ui::tasks::priority_color(3, &c)),
    );
    ui.spacing_mut().button_padding = vec2(5., 2.);
    ComboBox::from_id_salt("quick-language")
        .selected_text(bold(note_syntax::label(syntax), 14.))
        .width(0.)
        .height((ui.ctx().screen_rect().height() * 0.5).min(240.))
        .show_ui(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(4., 1.);
            ui.spacing_mut().interact_size.y = 20.;
            ui.spacing_mut().button_padding = vec2(4., 1.);
            // Keep the full list reachable inside a short, undecorated window.
            let rows = SYNTAXES.len().div_ceil(2);
            for row in 0..rows {
                ui.horizontal(|ui| {
                    for &(key, name) in SYNTAXES.iter().skip(row).step_by(rows) {
                        let selected = key == syntax;
                        if ui
                            .add_sized([134., 20.], SelectableLabel::new(selected, name))
                            .clicked()
                            && !selected
                        {
                            let mut labels = parse_tags(tags);
                            snippets::assign(&mut labels, &snippets::path(key));
                            *tags = labels.join(" ");
                            changed = true;
                        }
                    }
                });
            }
        });
    changed
}

fn line_count(text: &str) -> String {
    let n = text.split('\n').count();
    let noun = match (n % 100, n % 10) {
        (11..=14, _) => "строк",
        (_, 1) => "строка",
        (_, 2..=4) => "строки",
        _ => "строк",
    };
    format!("{n} {noun}")
}

pub(super) fn show(
    ui: &mut Ui,
    id: Id,
    draft: &mut Draft,
    tags: &mut String,
    catalog: &[(String, usize)],
    snippet: note_syntax::Snippet,
) -> Response {
    let title = note_syntax::title_field(
        ui,
        id.with("title"),
        &mut draft.snippet_title,
        ui.available_width(),
        true,
    );
    let mut focus = title.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
    let mut changed = title.changed();
    ui.add_space(4.);
    let mut response = note_syntax::card(ui)
        .inner_margin(Margin::symmetric(13, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(5., 4.);
            ui.horizontal(|ui| {
                if language(ui, snippet.language, tags) {
                    focus = true;
                    changed = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(small(line_count(&draft.body)).color(palette(ui.ctx()).muted));
                });
            });
            ui.separator();
            note_syntax::editor(ui, id, &mut draft.body, snippet, 65., catalog)
        })
        .inner;
    if focus {
        response.request_focus();
    }
    if changed {
        response.mark_changed();
        ui.ctx().request_repaint();
    }
    response
}
