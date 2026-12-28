//! Live Markdown keeps the exact edit buffer in the galley. Only delimiter
//! glyphs away from the caret/selection shrink, so copy, undo and tag/task
//! offsets still refer to the unmodified source.
use super::*;
use eframe::egui::text::CCursorRange;

#[derive(Clone, Copy, PartialEq, Default, Debug)]
struct Style {
    heading: Option<HeadingLevel>,
    strong: usize,
    italic: usize,
    strike: usize,
    link: bool,
    marked: bool,
    code: bool,
    delimiter: bool,
}

#[derive(Default)]
struct Source(Vec<(Range<usize>, Style)>);

impl Source {
    fn push(&mut self, range: Range<usize>, style: Style) {
        if style != Style::default() && !range.is_empty() {
            self.0.push((range, style));
        }
    }

    fn delimiter(&mut self, range: Range<usize>, style: Style) {
        self.push(
            range,
            Style {
                delimiter: true,
                ..style
            },
        );
    }

    fn wrapped(&mut self, range: Range<usize>, width: usize, style: Style) {
        self.delimiter(range.start..range.start + width, style);
        self.push(range.start + width..range.end - width, style);
        self.delimiter(range.end - width..range.end, style);
    }
}

impl cache::ComputerMut<&str, Arc<[(Range<usize>, Style)]>> for Source {
    fn compute(&mut self, text: &str) -> Arc<[(Range<usize>, Style)]> {
        let mut style = Style::default();
        for (event, range) in parse(text).into_offset_iter() {
            let raw = &text[range.clone()];
            match event {
                Event::Start(Tag::CodeBlock(_)) => {
                    style.code = true;
                    self.push(range, style);
                }
                Event::End(TagEnd::CodeBlock) => style.code = false,
                Event::Code(_) => {
                    let width = raw.bytes().take_while(|&b| b == b'`').count();
                    let code = Style {
                        code: true,
                        ..style
                    };
                    if width > 0
                        && raw.len() >= 2 * width
                        && raw.bytes().rev().take(width).all(|b| b == b'`')
                    {
                        self.wrapped(range, width, code);
                    } else {
                        self.push(range, code);
                    }
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    style.heading = Some(level);
                    let prefix = raw.bytes().take_while(|&b| b == b'#').count();
                    if prefix > 0 && raw[prefix..].starts_with([' ', '\t']) {
                        self.delimiter(range.start..range.start + prefix + 1, style);
                    }
                }
                Event::End(TagEnd::Heading(_)) => style.heading = None,
                Event::Start(Tag::Strong) => {
                    style.strong += 1;
                    self.delimiter(range.start..range.start + 2, style);
                }
                Event::End(TagEnd::Strong) => {
                    self.delimiter(range.end - 2..range.end, style);
                    style.strong -= 1;
                }
                Event::Start(Tag::Emphasis) => {
                    style.italic += 1;
                    self.delimiter(range.start..range.start + 1, style);
                }
                Event::End(TagEnd::Emphasis) => {
                    self.delimiter(range.end - 1..range.end, style);
                    style.italic -= 1;
                }
                Event::Start(Tag::Strikethrough) => {
                    style.strike += 1;
                    self.delimiter(
                        range.start..range.start + if raw.starts_with("~~") { 2 } else { 1 },
                        style,
                    );
                }
                Event::End(TagEnd::Strikethrough) => {
                    self.delimiter(
                        range.end - if raw.ends_with("~~") { 2 } else { 1 }..range.end,
                        style,
                    );
                    style.strike -= 1;
                }
                Event::Start(Tag::Link { .. }) => style.link = true,
                Event::End(TagEnd::Link) => style.link = false,
                Event::Text(s) if !style.code => {
                    if !style.link && s.contains("==") && raw == &*s {
                        mark::split(text, range, |r, marked| {
                            if marked {
                                self.wrapped(r.start - 2..r.end + 2, 2, Style { marked, ..style });
                            } else {
                                self.push(r, style);
                            }
                        });
                    } else {
                        self.push(range, style);
                    }
                }
                _ => {}
            }
            // Dense generated Markdown should remain cheap to edit.
            if self.0.len() > 8192 {
                self.0.clear();
                return Arc::default();
            }
        }
        std::mem::take(&mut self.0).into()
    }
}

fn selected_lines(text: &str, selection: Option<CCursorRange>) -> Range<usize> {
    let Some(selection) = selection else {
        return 0..0;
    };
    let [a, b] = selection.sorted();
    let start = text.byte_index_from_char_index(a.index);
    let end = text.byte_index_from_char_index(b.index);
    text[..start].rfind('\n').map_or(0, |p| p + 1)
        ..text[end..].find('\n').map_or(text.len(), |p| p + end)
}

struct Faces {
    bold: FontId,
    code: FontId,
    colors: Palette,
}

impl Faces {
    fn format(&self, format: &mut TextFormat, style: Style, active: bool) {
        let colors = &self.colors;
        if style.code {
            format.font_id = self.code.clone();
        } else if style.strong > 0 || style.heading.is_some() {
            format.font_id = self.bold.clone();
            format.font_id.size *= match style.heading {
                Some(HeadingLevel::H1) => 1.5,
                Some(HeadingLevel::H2) => 1.3,
                Some(_) => 1.12,
                None => 1.,
            };
        }
        if style.delimiter {
            if active {
                format.color = colors.muted;
            } else {
                // Keep one glyph per character for egui's cursor mapping.
                format.color = Color32::TRANSPARENT;
                format.font_id.size = 1.;
            }
            return;
        }
        format.italics |= style.italic > 0;
        if style.strike > 0 {
            format.strikethrough = Stroke::new(1_f32, colors.muted);
        }
        if format.underline == Stroke::NONE {
            if style.link {
                format.color = colors.accent;
            }
            if style.marked {
                format.background = mark::fill(colors);
            }
        }
    }
}

pub(in crate::ui) fn style_source(
    ctx: &Context,
    job: &mut LayoutJob,
    cursor: Option<CCursorRange>,
) {
    let text = job.text.as_str();
    if text.len() > crate::ui::task_input::MAX_LIVE_BYTES || text.is_empty() {
        return;
    }
    type Cache = cache::FrameCache<Arc<[(Range<usize>, Style)]>, Source>;
    let spans = ctx.memory_mut(|m| m.caches.cache::<Cache>().get(text));
    if spans.is_empty() {
        return;
    }
    let active = selected_lines(text, cursor);
    let mut bold = fonts::note(ctx, 16., true);
    if !ctx.fonts(|f| f.families().contains(&bold.family)) {
        bold.family = FontFamily::Proportional;
    }
    let faces = Faces {
        bold,
        code: fonts::code(ctx, 14.),
        colors: palette(ctx),
    };
    // Overlay the ordered source spans on the existing schedule highlights.
    let mut spans = spans.iter().peekable();
    for mut section in std::mem::take(&mut job.sections) {
        while let Some((range, style)) = spans.peek() {
            if section.byte_range.is_empty() || range.start >= section.byte_range.end {
                break;
            }
            if range.end <= section.byte_range.start {
                spans.next();
                continue;
            }
            if section.byte_range.start < range.start {
                let mut left = section.clone();
                left.byte_range.end = range.start;
                job.sections.push(left);
                section.byte_range.start = range.start;
            }
            let mut run = section.clone();
            run.byte_range.end = range.end.min(section.byte_range.end);
            faces.format(&mut run.format, *style, active.contains(&range.start));
            section.byte_range.start = run.byte_range.end;
            job.sections.push(run);
        }
        if !section.byte_range.is_empty() {
            job.sections.push(section);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{cache::ComputerMut, text::CCursor};

    #[test]
    fn cursor_and_selection_reveal_only_their_own_lines_without_changing_text() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let source = "# Заголовок\n**текст** и ==важно==\n*курсив* и ~~нет~~\n`**код**`";
        let char_at = |s: &str| CCursor::new(source[..source.find(s).unwrap()].chars().count());
        let selection = CCursorRange::two(char_at("важно"), char_at("курсив"));
        let _ = ctx.run(Default::default(), |ctx| {
            let mut job = LayoutJob::simple(
                source.to_owned(),
                FontId::proportional(16.),
                palette(ctx).ink,
                600.,
            );
            style_source(ctx, &mut job, Some(selection));
            let format = |s: &str| {
                &job.sections
                    .iter()
                    .find(|r| r.byte_range.contains(&source.find(s).unwrap()))
                    .unwrap()
                    .format
            };
            assert_eq!(format("#").color, Color32::TRANSPARENT);
            assert!(format("Заголовок").font_id.size > 16.);
            assert_eq!(format("**").color, palette(ctx).muted);
            assert_eq!(format("текст").font_id, fonts::note(ctx, 16., true));
            assert_eq!(format("важно").background, mark::fill(&palette(ctx)));
            assert!(format("курсив").italics);
            assert!(format("нет").strikethrough.width > 0.);
            assert_eq!(format("`").color, Color32::TRANSPARENT);
            assert_eq!(format("код").font_id, fonts::code(ctx, 14.));
            assert_eq!(job.text, source);
            let galley = ctx.fonts(|f| f.layout_job(job));
            assert_eq!(galley.text(), source);
            assert_eq!(galley.end().ccursor.index, source.chars().count());
        });
    }

    #[test]
    fn nested_and_partial_markup_only_splits_on_valid_character_boundaries() {
        for input in [
            "### ***тема*** и ~~готово~~\n\n```\n**код**\n```",
            "**==вместе==** и [ссылка](https://example.org)",
            "    ==код==\n\n\tещё\n\n- [ ] завтра в 10:00",
            "[[запись|метка]] и [[файл]]",
            "\\*буква и **слово* _другое_ ~а~",
            "##  Пример\r\n\r\n| _имя_ | **код** |\r\n|---|---|\r\n",
            "🙂\n\n==текст== #тег\n`` `проба` ``",
        ] {
            for cut in input.char_indices().map(|(i, _)| i).chain([input.len()]) {
                let text = &input[..cut];
                let slices = Source::default().compute(text);
                let mut end = 0;
                for (r, _) in slices.iter() {
                    assert!(text.get(r.clone()).is_some(), "{text}: {r:?}");
                    assert!(end <= r.start, "{text}: {slices:?}");
                    end = r.end;
                }
            }
        }
    }

    #[test]
    fn delimiters_on_a_different_line_are_not_revealed_by_a_multibyte_caret() {
        let text = "ёж\n**кот**\nпёс";
        assert_eq!(
            &text[selected_lines(text, Some(CCursorRange::one(CCursor::new(4))))],
            "**кот**"
        );
    }
}
