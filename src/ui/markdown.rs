//! Read-only Markdown. HTML is inert text and image nodes only contribute alt text.
use super::{palette, Palette};
use eframe::egui::{text::LayoutJob, *};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::ops::Range;

fn parse(body: &str) -> Parser<'_> {
    Parser::new_ext(
        body,
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    )
}

/// The list and the finder already show tags on their own line. Suppress a
/// trailing group of hashtags there without touching the editor or raw text.
pub(super) fn entry_summary(entry: &crate::store::Entry) -> (String, String) {
    let text = entry.body.trim_end();
    if entry.tags.is_empty() || text.len() > 4096 {
        return summary(text);
    }
    let mut body = text;
    for token in text.split_whitespace().rev() {
        let Some(tag) = token.strip_prefix('#') else {
            break;
        };
        if !entry.tags.iter().any(|name| name == tag) {
            break;
        }
        body = body[..body.len() - token.len()].trim_end();
    }
    summary(if body.is_empty() { text } else { body })
}

/// Bound the work per visible list item, even for a pasted log.
fn summary(body: &str) -> (String, String) {
    let body = body.trim_start();
    let mut plain = String::new();
    for event in parse(&body[..body.floor_char_boundary(4096)]) {
        match event {
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::Html(s) => {
                plain.push_str(&s)
            }
            Event::SoftBreak
            | Event::HardBreak
            | Event::Start(Tag::Item)
            | Event::End(
                TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::CodeBlock | TagEnd::Item,
            ) => plain.push('\n'),
            _ => {}
        }
    }
    let mut lines = plain.lines().map(str::trim).filter(|s| !s.is_empty());
    let title = lines.next().unwrap_or_default().chars().take(128).collect();
    let preview = lines
        .flat_map(|s| s.chars().chain([' ']))
        .take(180)
        .collect::<String>();
    (title, preview.trim_end().to_owned())
}

fn web_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !rest.is_empty()
        && !rest.starts_with(['/', '?', '#'])
        && !rest
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}

enum Marker {
    Label(String),
    Task(bool),
}

#[derive(Default)]
struct Block {
    text: LayoutJob,
    marker: Option<Marker>,
    heading: Option<HeadingLevel>,
    language: Option<String>,
    raw_indented_code: bool,
    strong: usize,
    italic: usize,
    strike: usize,
    link: Option<(usize, String)>,
    links: Vec<(Range<usize>, String)>,
}

impl Block {
    fn append(&mut self, text: &str, code: bool, quote: bool, bold: &FontFamily, colors: &Palette) {
        if self.language.is_some() {
            if !self.raw_indented_code {
                self.text.text.push_str(text);
            }
            return;
        }
        let size = match self.heading {
            Some(HeadingLevel::H1) => 28.,
            Some(HeadingLevel::H2) => 23.,
            Some(HeadingLevel::H3) => 20.,
            Some(_) => 17.,
            None => 16.,
        };
        let link = self.link.is_some();
        let emphasized = self.heading.is_some() || self.strong > 0;
        let font_id = if code {
            FontId::monospace(size - 1.)
        } else if emphasized {
            let fallback = *bold == FontFamily::Proportional;
            FontId::new(if fallback { size + 1. } else { size }, bold.clone())
        } else {
            FontId::proportional(size)
        };
        self.text.append(
            text,
            0.,
            TextFormat {
                font_id,
                line_height: Some(size * 1.4),
                color: if link {
                    colors.accent
                } else if quote && !emphasized {
                    colors.muted
                } else {
                    colors.ink
                },
                background: if code {
                    colors.pale
                } else {
                    Color32::TRANSPARENT
                },
                italics: self.italic > 0,
                strikethrough: if self.strike > 0 {
                    Stroke::new(1_f32, colors.muted)
                } else {
                    Stroke::NONE
                },
                underline: if link {
                    Stroke::new(1_f32, colors.accent)
                } else {
                    Stroke::NONE
                },
                ..Default::default()
            },
        );
    }

    fn flush(&mut self, ui: &mut Ui, depth: usize, quotes: usize, colors: &Palette) {
        let block = std::mem::take(self);
        if block.text.text.is_empty() && block.marker.is_none() && block.language.is_none() {
            return;
        }
        let indent = (depth * 26 + quotes * 15).min(118) as i8;
        if block.heading.is_some() {
            ui.add_space(6.);
        }
        let rect = Frame::new()
            .inner_margin(Margin {
                left: indent,
                ..Default::default()
            })
            .show(ui, |ui| {
                if let Some(lang) = block.language {
                    code_block(ui, &lang, &block.text.text, colors);
                } else if !block.text.text.is_empty() {
                    paragraph(ui, block.text, &block.links);
                } else {
                    ui.add_space(22.);
                }
            })
            .response
            .rect;
        let p = ui.painter();
        if quotes > 0 {
            p.vline(
                rect.left() + 3.,
                rect.y_range(),
                Stroke::new(3_f32, colors.accent),
            );
        }
        let center = rect.left_top() + vec2(indent as f32 - 14., 11.);
        match block.marker {
            Some(Marker::Label(label)) => {
                p.text(
                    center + vec2(5., 0.),
                    Align2::RIGHT_CENTER,
                    label,
                    FontId::proportional(15.),
                    colors.accent,
                );
            }
            Some(Marker::Task(done)) => {
                let area = Rect::from_center_size(center, Vec2::splat(15.));
                if done {
                    p.rect_filled(area, 4., colors.fill);
                    p.line_segment(
                        [center + vec2(-4., 0.), center + vec2(-1., 3.)],
                        Stroke::new(1.7_f32, colors.on_fill),
                    );
                    p.line_segment(
                        [center + vec2(-1., 3.), center + vec2(4., -3.)],
                        Stroke::new(1.7_f32, colors.on_fill),
                    );
                } else {
                    p.rect_stroke(
                        area,
                        4.,
                        Stroke::new(1.3_f32, colors.muted),
                        StrokeKind::Inside,
                    );
                }
            }
            None => {}
        }
    }
}

fn code_block(ui: &mut Ui, lang: &str, code: &str, colors: &Palette) {
    Frame::new()
        .fill(colors.pale)
        .stroke(Stroke::new(1_f32, colors.line))
        .inner_margin(12)
        .corner_radius(9)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(lang)
                        .monospace()
                        .size(13.)
                        .color(colors.muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Копировать код").clicked() {
                        ui.ctx().copy_text(code.to_owned());
                    }
                });
            });
            ScrollArea::horizontal()
                .id_salt(ui.next_auto_id())
                .show(ui, |ui| {
                    let text = code.strip_suffix('\n').unwrap_or(code);
                    ui.add(
                        Label::new(RichText::new(text).monospace().color(colors.ink))
                            .extend()
                            .selectable(true),
                    );
                });
        });
}

// Use a single selectable galley so mixed styles wrap like one paragraph. A link
// is active only over its own glyphs, even when its label wraps onto another row.
fn paragraph(ui: &mut Ui, mut text: LayoutJob, links: &[(Range<usize>, String)]) {
    text.wrap.max_width = ui.available_width();
    let galley = ui.fonts(|f| f.layout_job(text));
    let response = ui.add(Label::new(galley.clone()).selectable(true));
    if links.is_empty() {
        return;
    }
    let Some(pos) = response.hover_pos() else {
        return;
    };
    let offset = pos - response.rect.min;
    let section = galley
        .rows
        .iter()
        .find(|row| row.rect.y_range().contains(offset.y))
        .and_then(|row| {
            row.glyphs
                .iter()
                .find(|g| g.pos.x <= offset.x && offset.x < g.max_x())
        })
        .map(|glyph| glyph.section_index as usize);
    if let Some((_, url)) = links
        .iter()
        .find(|(range, _)| section.is_some_and(|i| range.contains(&i)))
    {
        if response.clicked() {
            ui.ctx().open_url(OpenUrl::new_tab(url));
        }
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(url);
    }
}

pub(super) fn render(ui: &mut Ui, body: &str) {
    let colors = palette(ui.ctx());
    let bold = FontFamily::Name("bold".into());
    let bold = if ui.fonts(|fonts| fonts.families().contains(&bold)) {
        bold
    } else {
        FontFamily::Proportional
    };
    let mut lists = Vec::new();
    let mut quotes = 0;
    let mut block = Block::default();
    for (event, span) in parse(body).into_offset_iter() {
        let depth = lists.len();
        let quote = quotes > 0;
        match event {
            Event::Start(Tag::List(start)) => {
                block.flush(ui, depth, quotes, &colors);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                let bullet = match lists.last_mut() {
                    Some(Some(n)) => {
                        let label = format!("{n}.");
                        *n += 1;
                        label
                    }
                    _ => "•".to_owned(),
                };
                block.marker = Some(Marker::Label(bullet));
            }
            Event::TaskListMarker(done) => block.marker = Some(Marker::Task(done)),
            Event::Start(Tag::BlockQuote(_)) => {
                if !block.text.text.is_empty() {
                    block.flush(ui, depth, quotes, &colors);
                }
                quotes += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                block.flush(ui, depth, quotes, &colors);
                quotes -= 1;
            }
            Event::Start(Tag::Heading { level, .. }) => block.heading = Some(level),
            Event::Start(Tag::Paragraph) if depth == 0 && !quote => {
                let prefix = body[..span.start].rsplit('\n').next().unwrap_or_default();
                if !prefix.is_empty() && prefix.trim().is_empty() {
                    block.append(prefix, false, quote, &bold, &colors);
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(ref info) => {
                        info.split_whitespace().next().unwrap_or("Код")
                    }
                    CodeBlockKind::Indented => {
                        // CommonMark drops four spaces from every indented line.
                        // Top-level pasted snippets must round-trip with those spaces.
                        if depth == 0 && !quote {
                            block.raw_indented_code = true;
                            let start = body[..span.start].rfind('\n').map_or(0, |i| i + 1);
                            block.text.text.push_str(&body[start..span.end]);
                        }
                        "Код"
                    }
                };
                block.language = Some(lang.chars().take(32).collect());
            }
            Event::Start(Tag::Strong) => block.strong += 1,
            Event::End(TagEnd::Strong) => block.strong -= 1,
            Event::Start(Tag::Emphasis) => block.italic += 1,
            Event::End(TagEnd::Emphasis) => block.italic -= 1,
            Event::Start(Tag::Strikethrough) => block.strike += 1,
            Event::End(TagEnd::Strikethrough) => block.strike -= 1,
            Event::Start(Tag::Link { dest_url, .. }) if web_link(&dest_url) => {
                block.link = Some((block.text.sections.len(), dest_url.into_string()));
            }
            Event::End(TagEnd::Link) => {
                if let Some((start, url)) = block.link.take() {
                    block.links.push((start..block.text.sections.len(), url));
                }
            }
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => {
                block.append(&s, false, quote, &bold, &colors)
            }
            Event::Code(s) => block.append(&s, true, quote, &bold, &colors),
            Event::SoftBreak | Event::HardBreak => {
                block.append("\n", false, quote, &bold, &colors);
                // Keep indentation in pasted snippets outside Markdown fences.
                if depth == 0 && !quote {
                    let rest = &body[span.end..];
                    let indent = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                    if indent > 0 {
                        block.append(&rest[..indent], false, quote, &bold, &colors);
                    }
                }
            }
            Event::Rule => {
                ui.separator();
            }
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock,
            ) => block.flush(ui, depth, quotes, &colors),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_keeps_tags_and_extracts_readable_lines() {
        let body = "\n## **Заметка** #работа\n\n- [x] *первый*\n- [ ] [второй](https://example.com) с `кодом`";
        assert_eq!(
            summary(body),
            ("Заметка #работа".into(), "первый второй с кодом".into())
        );
        assert_eq!(summary("```rs\nfn test() {}\n```").0, "fn test() {}");
        let long = format!("A{}", "я".repeat(2050));
        assert_eq!(summary(&long).0.chars().count(), 128);
    }

    #[test]
    fn only_explicit_web_urls_are_actionable() {
        assert!(web_link("HTTPS://example.com/a?q=1"));
        for url in [
            "file:///C:/app.exe",
            "javascript:alert(1)",
            "//example.com",
            "https://",
            "http://bad\npath",
        ] {
            assert!(!web_link(url));
        }
    }

    #[test]
    fn rendering_rich_text_does_not_launch_anything() {
        let ctx = Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                render(ui, "# Заголовок\n\n> **Текст** [ссылка](https://example.com)\n\n1. Задачи\n   - [x] ~~готово~~\n   - [ ] ещё\n\n![alt](file:///etc/passwd)\n\n```rust\n    run();\n```");
            });
        });
        assert!(output.platform_output.commands.is_empty());
    }

    #[test]
    fn code_preserves_indentation_with_and_without_fences() {
        let ctx = Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                render(
                    ui,
                    "    if ready:\n        start()\n\n```rs\n    run();\n```\n\nplain\n  snippet",
                );
            });
        });
        let text = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(label) => Some(label.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(text.contains(&"    if ready:\n        start()"));
        assert!(text.contains(&"    run();"));
        assert!(text.contains(&"plain\n  snippet"));
    }
}
