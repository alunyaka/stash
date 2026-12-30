//! The title, language and line numbers are chrome, never part of the source.
use super::*;
use stash::snippets;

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
                if let Some(key) =
                    note_syntax::language(ui, &draft.body, snippet.language, true, true)
                {
                    let mut labels = parse_tags(tags);
                    snippets::assign(&mut labels, &snippets::path(key));
                    *tags = labels.join(" ");
                    focus = true;
                    changed = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        small(note_syntax::line_count(&draft.body)).color(palette(ui.ctx()).muted),
                    );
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
