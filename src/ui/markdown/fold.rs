//! Reader-only folding. The outline is independent of task offsets and doesn't
//! put any persistent formatting state into the Markdown document.
use super::*;
use stash::store::links::Target;

#[derive(Default)]
struct Outline;

struct Section {
    title: String,
    level: HeadingLevel,
    heading: Range<usize>,
    end: usize,
}

impl cache::ComputerMut<&str, Arc<[Section]>> for Outline {
    fn compute(&mut self, body: &str) -> Arc<[Section]> {
        let mut sections: Vec<Section> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        let mut depth = 0usize;
        let mut in_title = false;
        for (event, span) in parse(body).into_offset_iter() {
            match event {
                Event::Start(Tag::List(_) | Tag::BlockQuote(_)) => depth += 1,
                Event::End(TagEnd::List(_) | TagEnd::BlockQuote(_)) => depth -= 1,
                Event::Start(Tag::Heading { level, .. }) if depth == 0 => {
                    while let Some(&index) = stack.last() {
                        if sections[index].level < level {
                            break;
                        }
                        sections[index].end = span.start;
                        stack.pop();
                    }
                    stack.push(sections.len());
                    sections.push(Section {
                        title: String::new(),
                        level,
                        heading: span,
                        end: body.len(),
                    });
                    in_title = true;
                }
                Event::End(TagEnd::Heading(_)) => in_title = false,
                _ if in_title => {
                    let title = &mut sections.last_mut().unwrap().title;
                    match event {
                        Event::Text(s) if s.contains("==") && body[span.clone()] == *s => {
                            mark::split(body, span, |r, _| title.push_str(&body[r]));
                        }
                        Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) => {
                            title.push_str(&s)
                        }
                        Event::SoftBreak | Event::HardBreak => title.push(' '),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        sections.into()
    }
}

pub(super) struct Sections {
    note: i64,
    outline: Arc<[Section]>,
    target: Option<usize>,
    pub hidden: Range<usize>,
}

impl Sections {
    pub fn new(ctx: &Context, body: &str, note: i64) -> Self {
        type Cache = cache::FrameCache<Arc<[Section]>, Outline>;
        let outline = if body.contains(['#', '=', '-']) {
            ctx.memory_mut(|m| m.caches.cache::<Cache>().get(body))
        } else {
            Arc::default()
        };
        let request = ctx.data(|d| d.get_temp::<String>(Id::new("jump-heading")));
        let target = request.and_then(|query| {
            let query = query.trim().to_lowercase();
            outline
                .iter()
                .find(|h| h.title.trim().to_lowercase() == query)
                .map(|h| h.heading.start)
        });
        Self {
            note,
            outline,
            target,
            hidden: 0..0,
        }
    }

    pub fn heading(&mut self, ctx: &Context, body: &str, start: usize) -> Option<Heading> {
        let index = self
            .outline
            .binary_search_by_key(&start, |h| h.heading.start)
            .ok()?;
        let section = &self.outline[index];
        if section.title.trim().is_empty() {
            return None;
        }
        let id = Id::new(("markdown-section", self.note, start, &section.title));
        let foldable = !body[section.heading.end..section.end].trim().is_empty();
        let reveal = self
            .target
            .is_some_and(|target| (start..section.end).contains(&target));
        let closed = foldable
            && ctx.data_mut(|d| {
                if reveal {
                    d.remove::<bool>(id);
                }
                d.get_temp::<bool>(id).unwrap_or_default()
            });
        if closed {
            self.hidden = section.heading.end..section.end;
        }
        Some(Heading {
            id,
            note: self.note,
            foldable,
            closed,
            jump: self.target == Some(start),
        })
    }
}

pub(super) struct Heading {
    id: Id,
    note: i64,
    pub foldable: bool,
    closed: bool,
    jump: bool,
}

impl Heading {
    pub fn menu(&self, response: &Response, title: &str) {
        let title = title.trim();
        if title.contains(['[', ']', '|', '\n', '\r']) {
            return;
        }
        response.context_menu(|ui| {
            let catalog = crate::ui::links::catalog(ui.ctx());
            if let Some(item) = catalog.get(Target::Note(self.note)) {
                if ui.button("Скопировать ссылку на заголовок").clicked()
                {
                    ui.ctx().copy_text(format!("[[{}#{title}]]", item.label));
                    ui.close_menu();
                }
            }
        });
    }

    pub fn control(&self, ui: &Ui, rect: Rect, first_line: f32, colors: &Palette) {
        if self.jump {
            ui.scroll_to_rect(rect, Some(Align::Min));
        }
        if !self.foldable {
            return;
        }
        let center = rect.left_top() + vec2(10., first_line / 2.);
        let area = Rect::from_center_size(center, Vec2::splat(21.));
        let response = ui.interact(area, self.id, Sense::click());
        let hot = response.hovered() || response.has_focus();
        if hot {
            ui.painter().rect_filled(area, 5, colors.tint);
        }
        let symbol = if self.closed {
            egui_phosphor::regular::CARET_RIGHT
        } else {
            egui_phosphor::regular::CARET_DOWN
        };
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            symbol,
            FontId::proportional(15.),
            if hot || self.closed {
                colors.accent
            } else {
                colors.muted
            },
        );
        let hint = if self.closed {
            "Раскрыть раздел"
        } else {
            "Свернуть раздел"
        };
        if response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint)
            .clicked()
        {
            ui.ctx().data_mut(|d| d.insert_temp(self.id, !self.closed));
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{cache::ComputerMut, Event as Input};

    #[test]
    fn folding_is_local_to_one_note_and_heading_jumps_expand_its_ancestors() {
        let body = "# Обзор\n\nТекст\n\n## **Раздел**\n\nСодержимое\n\n# Итог\n\nФинал";
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let frame = |id, events| {
            let out = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        assert!(render(ui, id, body, &[]).is_none());
                    });
                },
            );
            out.shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => {
                        Some((t.galley.text().to_owned(), t.pos + t.galley.size() / 2.))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let open = frame(1, vec![]);
        let pos = open
            .iter()
            .find(|(s, _)| s == egui_phosphor::regular::CARET_DOWN)
            .unwrap()
            .1;
        frame(1, vec![Input::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                1,
                vec![Input::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        let visible = |id| {
            frame(id, vec![])
                .into_iter()
                .map(|(s, _)| s)
                .collect::<Vec<_>>()
        };
        let closed = visible(1);
        assert!(closed.iter().any(|s| s == "Обзор"));
        assert!(!closed
            .iter()
            .any(|s| s == "Текст" || s == "Раздел" || s == "Содержимое"));
        assert!(closed.iter().any(|s| s == "Финал"));
        assert!(visible(2).iter().any(|s| s == "Содержимое"));
        let jump = Id::new("jump-heading");
        ctx.data_mut(|d| d.insert_temp(jump, "  рАЗДЕЛ ".to_owned()));
        assert!(visible(1).iter().any(|s| s == "Содержимое"));
        assert!(ctx.data(|d| d.get_temp::<String>(jump)).is_none());
        assert!(visible(1).iter().any(|s| s == "Текст"));
    }

    #[test]
    fn heading_menu_uses_unambiguous_catalog_label_and_plain_heading() {
        use stash::store::{Draft, Store};

        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::open(temp.path()).unwrap();
        let body = "# Обзор\n\n## **Глава**\n\nТекст";
        let draft = Draft {
            body: body.into(),
            ..Default::default()
        };
        store.insert(&draft).unwrap();
        let note = store.insert(&draft).unwrap();
        let catalog = Arc::new(store.links().unwrap());
        let item = catalog.get(Target::Note(note)).unwrap();
        assert_ne!(item.label, item.title);
        let expected = format!("[[{}#Глава]]", item.label);
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        crate::ui::links::install(&ctx, catalog);
        let frame = |events| {
            ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        render(ui, note, body, &[]);
                    });
                },
            )
        };
        let position = |output: &FullOutput, text: &str| {
            output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() / 2.),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {text:?}"))
        };
        let click = |pos, button| {
            frame(vec![Input::PointerMoved(pos)]);
            let send = |pressed| {
                frame(vec![Input::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }])
            };
            send(true);
            send(false)
        };
        let pos = position(&frame(vec![]), "Глава");
        click(pos, PointerButton::Secondary);
        let menu = position(&frame(vec![]), "Скопировать ссылку на заголовок");
        let out = click(menu, PointerButton::Primary);
        assert!(out
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, OutputCommand::CopyText(s) if s == &expected)));
    }

    #[test]
    fn only_top_level_headings_define_sections() {
        let body = "# Основной\n\n> # Цитата\n\n- # Список\n\n## **Раздел**\n\n```\n# код\n```\n\n# Другой";
        let mut outline = Outline;
        let result = outline.compute(body);
        assert_eq!(result.len(), 3);
        assert_eq!(result[1].title, "Раздел");
        assert_eq!(result[0].end, result[2].heading.start);
        assert_eq!(result[1].end, result[2].heading.start);
    }
}
