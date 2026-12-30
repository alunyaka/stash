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
    pub(super) language: &'static str,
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
) -> Response {
    let c = palette(ui.ctx());
    let font = fonts::note(ui.ctx(), if compact { 22. } else { 33. }, true);
    let hint = if compact {
        "Название сниппета (необязательно)"
    } else {
        "Название сниппета"
    };
    let response = ui.add(
        TextEdit::singleline(title)
            .id(id)
            .frame(false)
            .font(font.clone())
            .hint_text(RichText::new(hint).font(font).color(c.muted))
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
    response.on_hover_text("Необязательно. При копировании в буфер попадёт только код.")
}

pub(super) fn heading(ui: &mut Ui, title: &str) {
    if !title.is_empty() {
        ui.label(RichText::new(title).font(fonts::note(ui.ctx(), 22., true)));
        ui.add_space(4.);
    }
}

pub(super) fn title(ui: &mut Ui, title: &str, editable: bool) -> bool {
    if title.is_empty() && !editable {
        return false;
    }
    let title = if title.is_empty() {
        RichText::new("Название сниппета").color(palette(ui.ctx()).muted)
    } else {
        RichText::new(title)
    };
    let label = Label::new(title.font(fonts::note(ui.ctx(), 33., true)))
        .selectable(false)
        .wrap();
    let response = ui.add(if editable {
        label.sense(Sense::click())
    } else {
        label
    });
    ui.add_space(24.);
    editable && response.on_hover_cursor(CursorIcon::Text).clicked()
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
                        let (key, path, title, active) = if index == SYNTAXES.len() {
                            if selected.is_none() {
                                continue;
                            }
                            ("", String::new(), "Вернуть форматирование Markdown", false)
                        } else if let Some(&(key, name)) = SYNTAXES.get(index) {
                            (key, snippets::path(key), name, selected == Some(key))
                        } else {
                            continue;
                        };
                        let label = if path.is_empty() {
                            "Убрать тег".to_owned()
                        } else {
                            format!("#{path}")
                        };
                        let size = vec2((width - 6.) * 0.5, row_height);
                        if option(ui, size, key, &label, active)
                            .on_hover_text(title)
                            .clicked()
                        {
                            if !path.is_empty() {
                                tags.retain(|t| !crate::store::tasks::builtin(t));
                            }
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
    let compact = id != Id::new("edit-body") && id != Id::new("draft");
    let draw = |ui: &mut Ui, body: &mut String| {
        let colors = palette(ui.ctx());
        let editor = TextEdit::multiline(body)
            .lock_focus(true)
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
            leading(&mut job, &font, compact);
            job.wrap.max_width = width;
            ui.fonts(|f| f.layout_job(job))
        };
        let mut editor = editor
            .code_editor()
            .font(font.clone())
            .layouter(&mut layouter)
            .hint_text(RichText::new("Вставьте код без разметки…").color(colors.muted));
        let mut rect = ui.available_rect_before_wrap();
        rect.min.x += if compact { 42. } else { 50. };
        editor = editor.min_size(vec2(rect.width().max(1.), height));
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            let output = editor.show(ui);
            gutter(ui, &output.galley, output.galley_pos, &colors, true);
            output
        })
        .inner
    };
    if snippet.inline {
        // Keep completing #snippets/… after typing the root has already
        // switched this editor to code. Never suggest tags for comments.
        suggest::field(ui, id, body, suggest::Source::InlineSnippet, tags, draw)
    } else {
        suggest::field(ui, id, body, suggest::Source::Code, tags, draw)
    }
}

fn leading(job: &mut text::LayoutJob, font: &FontId, compact: bool) {
    for part in &mut job.sections {
        part.format.line_height = Some(font.size * if compact { 1.56 } else { 1.85 });
        part.format.valign = Align::Center;
    }
}

fn gutter(ui: &Ui, galley: &Galley, origin: Pos2, c: &Palette, wrapped: bool) {
    let clip = ui.clip_rect().translate(-origin.to_vec2());
    let first = galley.rows.partition_point(|row| row.max_y() < clip.top());
    let mut line = if wrapped {
        galley.rows[..first]
            .iter()
            .filter(|r| r.ends_with_newline)
            .count()
    } else {
        first
    };
    ui.painter().vline(
        origin.x - 15.,
        origin.y..=origin.y + galley.size().y,
        Stroke::new(1_f32, theme::mix(c.panel, c.ink, 12)),
    );
    for (i, row) in galley.rows.iter().enumerate().skip(first) {
        if row.min_y() > clip.bottom() {
            break;
        }
        if i == 0 || galley.rows[i - 1].ends_with_newline {
            ui.painter().text(
                pos2(origin.x - 28., origin.y + row.rect.center().y),
                Align2::RIGHT_CENTER,
                (line + 1).to_string(),
                fonts::code(ui.ctx(), 12.),
                c.muted,
            );
        }
        line += usize::from(row.ends_with_newline);
    }
}

pub(super) fn card(ui: &Ui) -> Frame {
    let c = palette(ui.ctx());
    Frame::new()
        .fill(theme::mix(c.panel, c.ink, 3))
        .stroke(Stroke::new(1_f32, theme::mix(c.panel, c.ink, 9)))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(18, 14))
}

// Shared by the compact tag picker and the language dropdown.
fn option(ui: &mut Ui, size: Vec2, key: &str, name: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, name)
    });
    if ui.is_rect_visible(rect) {
        let c = palette(ui.ctx());
        if response.hovered() || response.has_focus() || selected {
            ui.painter()
                .rect_filled(rect, 5, if selected { c.selected } else { c.hover });
        }
        let ink = if selected { c.accent } else { c.ink };
        let mark = if key.is_empty() {
            tag_icons::Mark::Glyph(icon::X)
        } else {
            tag_icons::language(ui.ctx(), key, 17.)
        };
        mark.paint(ui, rect.left_center() + vec2(15., 0.), 17., ink);
        let mut label = rect;
        label.min.x += 30.;
        list::line(ui.painter(), label, name, FontId::proportional(14.), ink);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn choices(ui: &mut Ui, syntax: &str, compact: bool, height: f32) -> Option<&'static str> {
    // Two columns keep the last languages reachable on a short quick capture.
    let columns = if compact { 2 } else { 1 };
    let rows = SYNTAXES.len().div_ceil(columns);
    let size = if compact {
        vec2(158., 21.)
    } else {
        vec2(184., 26.)
    };
    ui.set_width((size.x + 4.) * columns as f32 + 8.);
    ui.set_height(height.min((size.y + 2.) * rows as f32 - 2.));
    ui.spacing_mut().item_spacing = vec2(4., 2.);
    ui.spacing_mut().interact_size.y = size.y;
    let mut change = None;
    ScrollArea::vertical().max_height(height).show(ui, |ui| {
        for row in 0..rows {
            ui.horizontal(|ui| {
                for &(key, name) in SYNTAXES.iter().skip(row).step_by(rows) {
                    let selected = key == syntax;
                    if option(ui, size, key, name, selected).clicked() && !selected {
                        change = Some(key);
                    }
                }
            });
        }
    });
    change
}

// One hit target for the icon, language and chevron. Align all three to the
// same ink center regardless of the metrics of the chosen interface font.
pub(super) fn language(
    ui: &mut Ui,
    text: &str,
    syntax: &str,
    editable: bool,
    compact: bool,
) -> Option<&'static str> {
    let c = palette(ui.ctx());
    let (title, key) = if syntax == "auto" {
        let title = markdown::syntax::label("", text);
        let key = SYNTAXES
            .iter()
            .find(|(_, name)| *name == title)
            .map_or(syntax, |s| s.0);
        (title, key)
    } else {
        (label(syntax), syntax)
    };
    let p = ui.painter().clone();
    let font = bold_font(if compact { 14. } else { 15. });
    let label_width = p
        .layout_no_wrap(title.to_owned(), font.clone(), c.ink)
        .size()
        .x;
    let height = if compact { 25. } else { 32. };
    let extra = if editable { 55. } else { 30. };
    let width = (label_width.ceil() + extra + 1.).min((ui.available_width() - 44.).max(extra));
    let sense = if editable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    let center = rect.left_center();
    let id = response.id.with("snippet-language");
    if editable {
        response.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), title));
        if response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        if response.hovered() {
            p.rect_filled(rect.expand2(vec2(4., 0.)), 7, c.hover);
        } else if response.has_focus() {
            p.rect_stroke(rect, 7, Stroke::new(1_f32, c.line), StrokeKind::Inside);
        }
        controls::glyph(
            &p,
            rect.right_center() - vec2(11., 0.),
            icon::CARET_DOWN,
            14.,
            c.muted,
        );
    }
    let side = if compact { 19. } else { 22. };
    tag_icons::language(ui.ctx(), key, side).paint(
        ui,
        center + vec2(10., 0.),
        side,
        tasks::priority_color(3, &c),
    );
    let mut label = rect;
    label.min.x += 28.;
    label.max.x -= extra - 28.;
    list::line(&p, label, title, font, c.ink);
    if !editable {
        return None;
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let screen = ui.ctx().screen_rect();
    let above = rect.top() - screen.top();
    let below = screen.bottom() - rect.bottom();
    let height = (above.max(below) - 20.).clamp(60., 520.);
    popup_above_or_below_widget(
        ui,
        id,
        &response,
        if above > below {
            AboveOrBelow::Above
        } else {
            AboveOrBelow::Below
        },
        PopupCloseBehavior::CloseOnClick,
        |ui| choices(ui, syntax, compact, height),
    )
    .flatten()
}

/// The language changes only the tag. Keep both the title and the gutter out
/// of the clipboard even for a template or a snippet that also owns files.
pub(super) fn tools(ui: &mut Ui, text: &str, syntax: &str, editable: bool) -> Option<&'static str> {
    let c = palette(ui.ctx());
    let mut change = None;
    ui.horizontal(|ui| {
        change = language(ui, text, syntax, editable, false);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let caption = if syntax == "text" {
                "Копировать текст"
            } else {
                "Копировать код"
            };
            if tool(ui, icon::COPY, caption, c.muted).clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
        });
    });
    ui.separator();
    ui.add_space(6.);
    change
}

pub(super) fn line_count(text: &str) -> String {
    let n = text.split('\n').count();
    let noun = match (n % 100, n % 10) {
        (11..=14, _) => "строк",
        (_, 1) => "строка",
        (_, 2..=4) => "строки",
        _ => "строк",
    };
    format!("{n} {noun}")
}

pub(super) fn read(ui: &mut Ui, text: &str, syntax: &str) {
    let end = text.floor_char_boundary(16 * 1024);
    let count = if end < text.len() {
        "Начало сниппета".to_owned()
    } else {
        line_count(text)
    };
    let text = &text[..end];
    let c = palette(ui.ctx());
    card(ui)
        .inner_margin(Margin::symmetric(13, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(7., 4.);
            ui.horizontal(|ui| {
                language(ui, text, syntax, false, true);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(small(count).color(c.muted));
                });
            });
            ui.separator();
            code(ui, text, syntax, false);
        });
}

pub(super) fn code(ui: &mut Ui, text: &str, syntax: &str, full: bool) {
    let c = palette(ui.ctx());
    if syntax == "text" {
        fragments::label(
            ui,
            Label::new(RichText::new(text).font(fonts::note(ui.ctx(), 16., false))).wrap(),
            None,
        );
        return;
    }
    let font = fonts::code(ui.ctx(), 14.);
    let mut job = highlight(ui.ctx(), text, syntax, &c, font.clone());
    if full {
        leading(&mut job, &font, false);
    }
    ScrollArea::horizontal()
        .id_salt("whole-note")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let galley = ui.painter().layout_job(job);
            let mut rect = ui.available_rect_before_wrap();
            rect.min.x += (galley.rows.len().to_string().len() as f32 * 8. + 32.).max(50.);
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                gutter(ui, &galley, ui.next_widget_position(), &c, false);
                fragments::label(ui, Label::new(galley).extend(), None);
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_header_aligns_the_language_and_only_fills_on_hover() {
        let ctx = Context::default();
        setup(&ctx);
        let render = |events| {
            ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        tools(ui, "Get-Date", "powershell", true);
                    });
                },
            )
        };
        let first = render(vec![]);
        let label = |name: &str| {
            first
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .unwrap()
        };
        let title = label("PowerShell");
        let image = first
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r) if r.brush.is_some() => Some(r.rect),
                Shape::Mesh(m) => Some(m.calc_bounds()),
                _ => None,
            })
            .expect("language icon");
        for ink in [image, label(icon::CARET_DOWN), label(icon::COPY)] {
            assert!(
                (ink.center().y - title.center().y).abs() <= 1.,
                "{ink:?} vs {title:?}"
            );
        }
        assert!(image.right() < title.left());
        let background = |frame: &FullOutput| {
            frame.shapes.iter().any(|s| {
                matches!(&s.shape,
                Shape::Rect(r) if r.fill == palette(&ctx).hover && r.rect.contains(title.center()))
            })
        };
        assert!(!background(&first));
        let hover = render(vec![Event::PointerMoved(title.center())]);
        assert!(background(&hover));
        assert!(!background(&render(vec![Event::PointerMoved(pos2(
            400., 400.
        ))])));
    }
}
