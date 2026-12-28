//! The snippet tag belongs to the note. The code and clipboard share the original text.
use super::*;
use crate::{app::parse_tags, store::SYNTAXES};
use stash::snippets;

pub(super) fn label(syntax: &str) -> &'static str {
    SYNTAXES
        .iter()
        .find(|(key, _)| *key == syntax)
        .map_or("Код", |(_, title)| title)
}

#[derive(Clone, Copy)]
pub(super) struct Snippet {
    language: &'static str,
    inline: bool,
}

pub(super) fn snippet(body: &str, tags: &str) -> Option<Snippet> {
    let manual = parse_tags(tags);
    snippets::language(body, &manual).map(|language| Snippet {
        language,
        inline: !manual.iter().any(|t| snippets::is_snippet(t)),
    })
}

/// Keep the name out of the code editor, including its undo and copy buffers.
/// Request focus on the source only *after* it has processed this frame so
/// a paste followed by Enter cannot be applied to both fields.
pub(super) fn title_field(
    ui: &mut Ui,
    id: Id,
    title: &mut String,
    width: f32,
    compact: bool,
) -> bool {
    let c = palette(ui.ctx());
    let font = if compact {
        bold_font(17.)
    } else {
        fonts::note(ui.ctx(), 20., true)
    };
    let response = ui.add(
        TextEdit::singleline(title)
            .id(id)
            .frame(false)
            .font(font.clone())
            .hint_text(RichText::new("Название сниппета").font(font).color(c.muted))
            .desired_width(width)
            .vertical_align(Align::Center),
    );
    if response.changed() && title.contains(['\r', '\n']) {
        *title = title
            .lines()
            .collect::<Vec<_>>()
            .join(" ")
            .replace('\r', " ");
    }
    response
        .on_hover_text("Необязательно. При копировании в буфер попадёт только код.")
        .lost_focus()
        && ui.input(|i| i.key_pressed(Key::Enter))
}

pub(super) fn heading(ui: &mut Ui, title: &str) {
    if !title.is_empty() {
        let font = fonts::note(ui.ctx(), 22., true);
        ui.add(
            Label::new(RichText::new(title).font(font))
                .selectable(false)
                .wrap(),
        );
        ui.add_space(4.);
    }
}

// A shortcut for editing the tag field. It never changes the note body, and
// its selection is derived from the tags even before the first save.
pub(super) fn tag_menu(ui: &mut Ui, buffer: &mut String) -> bool {
    let c = palette(ui.ctx());
    let mut tags = parse_tags(buffer);
    let selected = snippets::language("", &tags);
    let button = tool(
        ui,
        icon::BRACKETS_CURLY,
        if selected.is_some() {
            "Изменить тег сниппета"
        } else {
            "Добавить тег сниппета"
        },
        if selected.is_some() {
            c.accent
        } else {
            c.muted
        },
    );
    let id = button.id.with("snippets");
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
            let width = 440_f32.min(screen.width() - 30.);
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(6., if short { 0. } else { 2. });
            ui.spacing_mut().interact_size.y = row_height;
            ui.spacing_mut().button_padding.y = 1.;
            if !short {
                ui.label(small("Тег сниппета").color(c.muted));
                ui.separator();
            }
            let rows = (SYNTAXES.len() + 1).div_ceil(2);
            for row in 0..rows {
                ui.horizontal(|ui| {
                    for index in [row, row + rows] {
                        let (path, title, active) = if index == SYNTAXES.len() {
                            if selected.is_none() {
                                continue;
                            }
                            (String::new(), "Вернуть форматирование Markdown", false)
                        } else if let Some(&(key, name)) = SYNTAXES.get(index) {
                            (snippets::path(key), name, selected == Some(key))
                        } else {
                            continue;
                        };
                        let label = if path.is_empty() {
                            "Убрать тег".to_owned()
                        } else {
                            format!("#{path}")
                        };
                        let label = RichText::new(label).size(if short { 13. } else { 14. });
                        if ui
                            .add_sized(
                                [(width - 6.) * 0.5, row_height],
                                SelectableLabel::new(active, label),
                            )
                            .on_hover_text(title)
                            .clicked()
                        {
                            snippets::assign(&mut tags, &path);
                            *buffer = tags.join(" ");
                            changed = true;
                            ui.memory_mut(|m| m.close_popup());
                        }
                    }
                });
            }
        },
    );
    if changed {
        ui.ctx().request_repaint();
    }
    changed
}

fn highlight(
    ctx: &Context,
    text: &str,
    syntax: &str,
    c: &Palette,
    font: FontId,
) -> text::LayoutJob {
    let lang = if syntax == "auto" {
        markdown::syntax::label("", text)
    } else {
        syntax
    };
    markdown::syntax::highlight(Some(ctx), lang, text, c, font)
}

pub(super) fn editor(
    ui: &mut Ui,
    id: Id,
    body: &mut String,
    snippet: Snippet,
    height: f32,
    tags: &[(String, usize)],
) -> Response {
    let draw = |ui: &mut Ui, body: &mut String| {
        let colors = palette(ui.ctx());
        let editor = TextEdit::multiline(body)
            .id(id)
            .frame(false)
            .desired_width(f32::INFINITY)
            .min_size(vec2(ui.available_width(), height))
            .desired_rows(3);
        if snippet.language == "text" {
            return editor
                .font(fonts::note(ui.ctx(), 16., false))
                .hint_text(RichText::new("Введите текст…").color(colors.muted))
                .show(ui);
        }
        let font = fonts::code(ui.ctx(), 14.);
        let mut layouter = |ui: &Ui, text: &str, width: f32| {
            let mut job = highlight(ui.ctx(), text, snippet.language, &colors, font.clone());
            job.wrap.max_width = width;
            ui.fonts(|f| f.layout_job(job))
        };
        editor
            .code_editor()
            .font(font.clone())
            .layouter(&mut layouter)
            .hint_text(RichText::new("Вставьте код без разметки…").color(colors.muted))
            .show(ui)
    };
    if snippet.inline {
        // Keep completing #snippets/… after typing the root has already
        // switched this editor to code. Never suggest tags for comments.
        suggest::field(ui, id, body, suggest::Source::InlineSnippet, tags, draw)
    } else {
        suggest::field(ui, id, body, suggest::Source::Code, tags, draw)
    }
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
    let job = highlight(ui.ctx(), text, syntax, &c, fonts::code(ui.ctx(), 14.));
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
                    let galley = ui.painter().layout_job(job);
                    let width = galley.rows.len().to_string().len().max(2) as f32 * 8. + 12.;
                    let mut rect = ui.available_rect_before_wrap();
                    rect.min.x += width;
                    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                        let origin = ui.next_widget_position().to_vec2();
                        let clip = ui.clip_rect().translate(-origin);
                        let first = galley.rows.partition_point(|row| row.max_y() < clip.top());
                        for (i, row) in galley.rows.iter().enumerate().skip(first) {
                            if row.min_y() > clip.bottom() {
                                break;
                            }
                            ui.painter().text(
                                pos2(origin.x - 10., origin.y + row.rect.center().y),
                                Align2::RIGHT_CENTER,
                                (i + 1).to_string(),
                                FontId::monospace(12.),
                                c.muted,
                            );
                        }
                        ui.add(Label::new(galley).extend().selectable(true));
                    });
                });
        });
}
