//! The selected result is a read-only view. Nothing here edits a task, runs
//! an attachment or changes the current editor in the main window.
use super::*;
use crate::store::{is_image, tasks::Task, Attachment};

const LIMIT_BYTES: usize = 16 * 1024;

impl Finder {
    pub(super) fn preview_note(&mut self, ui: &mut Ui, thumbs: &mut Thumbnails, c: Palette) {
        let index = self.file_index(self.selected);
        if let Some(i) = index {
            let Some(file) = self.result(self.selected).and_then(|row| row.files.get(i)) else {
                return;
            };
            // The file browser already knows how to read just the first page
            // on a worker. A late result belongs only to its own preview.
            if !is_image(&file.name)
                && self
                    .file_preview
                    .as_ref()
                    .is_none_or(|prev| prev.path != file.path)
            {
                self.file_preview = Some(files::Preview::open(ui.ctx(), i, file));
            }
        }
        let Some(entry) = self.result(self.selected) else {
            return;
        };
        ScrollArea::vertical()
            .id_salt(("finder-preview", entry.id, index))
            .max_height(PREVIEW)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(9., 8.);
                ui.add_space(18.);
                if let Some(i) = index {
                    let file = &entry.files[i];
                    note_syntax::heading(ui, &file.name);
                    let caption = rows::parent_title(ui.ctx(), entry);
                    let size = attachment::size(file.size).replace('.', ",");
                    ui.add(Label::new(format!("{caption}   ·   {size}")).truncate());
                    if is_image(&file.name) {
                        photo(ui, file, thumbs, c);
                    } else if let Some(text) = self
                        .file_preview
                        .as_ref()
                        .and_then(files::Preview::page_text)
                    {
                        let text = &text[..text.floor_char_boundary(LIMIT_BYTES)];
                        let language = markdown::syntax::file_language(&file.name, text);
                        note_syntax::card(ui)
                            .inner_margin(Margin::symmetric(13, 9))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label(small("Начало файла").color(c.muted));
                                note_syntax::code(ui, text, language, false);
                            });
                    }
                } else {
                    entry_preview(ui, entry, c);
                    for file in &entry.files {
                        if is_image(&file.name) {
                            photo(ui, file, thumbs, c);
                        } else {
                            attachment_row(ui, file, c);
                        }
                    }
                }
                ui.add_space(18.);
            });
    }
}

fn entry_preview(ui: &mut Ui, entry: &Entry, c: Palette) {
    let end = entry.body.floor_char_boundary(LIMIT_BYTES);
    if let Some(syntax) = &entry.syntax {
        note_syntax::heading(ui, &entry.snippet_title);
        note_syntax::read(ui, &entry.body, syntax);
    } else {
        let mut body = &entry.body[..end];
        if let Some(task) = rows::task(entry) {
            task_header(ui, &task, c);
            body = body
                .split_once('\n')
                .map_or("", |(_, description)| description);
        } else if let Some((first, rest)) = body.split_once('\n') {
            // Only promote an unformatted title. Keep Markdown headings,
            // links, fenced code and lists in the original parser.
            let title = first.trim_end();
            if !title.is_empty()
                && !rest.trim_start().starts_with(['-', '='])
                && title == markdown::cached_summary(ui.ctx(), entry).0
            {
                note_syntax::heading(ui, title);
                body = rest;
            }
        }
        if !body.is_empty() {
            markdown::read_only(ui, body, &[]);
        }
    }
    if end < entry.body.len() {
        ui.label(small("Enter  Открыть запись целиком").color(c.muted));
    }
}

fn task_header(ui: &mut Ui, task: &Task, c: Palette) {
    let color = tasks::priority_color(task.priority, &c);
    ui.horizontal_top(|ui| {
        let (_, area) = ui.allocate_space(vec2(22., 30.));
        rows::circle(ui.painter(), area.center(), color, task.done, c);
        let title = links::task_summary(&task.title);
        ui.add(Label::new(RichText::new(title).font(fonts::note(ui.ctx(), 23., true))).wrap());
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        let due = if !task.done && task.due.is_some() {
            c.accent
        } else {
            c.muted
        };
        let date = format!("{}  {}", icon::CALENDAR_BLANK, rows::date(task));
        ui.label(RichText::new(date).size(14.).color(due));
        if let Some(rule) = task.repeat {
            ui.add_space(8.);
            ui.label(
                RichText::new(format!("{}  {}", icon::REPEAT, rule.label()))
                    .size(14.)
                    .color(c.muted),
            );
        }
        let name = match task.priority {
            1 => "Срочный приоритет",
            2 => "Высокий приоритет",
            3 => "Средний приоритет",
            _ => return,
        };
        ui.add_space(8.);
        ui.label(RichText::new(icon::FLAG).size(17.).color(color));
        ui.label(RichText::new(name).size(14.).color(c.muted));
    });
    ui.add_space(4.);
}

fn attachment_row(ui: &mut Ui, file: &Attachment, c: Palette) {
    let (_, area) = ui.allocate_space(vec2(ui.available_width(), 44.));
    if !ui.is_rect_visible(area) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(area, 9, c.pale);
    let mut text = area.shrink2(vec2(12., 0.));
    text.max.x = p
        .text(
            text.right_center(),
            Align2::RIGHT_CENTER,
            attachment::size(file.size).replace('.', ","),
            FontId::proportional(12.),
            c.muted,
        )
        .left()
        - 10.;
    let name = format!("{}   {}", icon::FILE_TEXT, file.name);
    list::line(p, text, &name, FontId::proportional(14.), c.ink);
}

fn photo(ui: &mut Ui, file: &Attachment, thumbs: &mut Thumbnails, c: Palette) {
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), 126.), Sense::hover());
    if !ui.is_rect_visible(area) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(area, 10, c.pale);
    if let Some(image) = thumbs.texture(ui.ctx(), &file.path) {
        let scale = area.size() / image.size_vec2();
        let uv = Rect::from_center_size(pos2(0.5, 0.5), scale / scale.max_elem());
        Image::new(&image)
            .uv(uv)
            .corner_radius(10)
            .paint_at(ui, area);
    } else {
        list::line(
            p,
            area.shrink(12.),
            &file.name,
            FontId::proportional(14.),
            c.muted,
        );
    }
    response.on_hover_text(&file.name);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Incoming};

    fn draw(ctx: &Context, finder: &mut Finder) -> String {
        let mut labels = String::new();
        let output = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.set_width(600.);
                finder.preview_note(ui, &mut Thumbnails::default(), palette(ctx));
            });
        });
        for shape in output.shapes {
            if let Shape::Text(text) = shape.shape {
                labels.push_str(text.galley.text());
            }
        }
        labels
    }

    #[test]
    fn task_preview_shows_properties_without_rewriting_the_source() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let body = "- [ ] Проверить импорт @due(2099-04-21T10:00) @p2\r\n\r\nСверить отчёт";
        db.insert(&Draft {
            body: body.into(),
            tags: vec!["tasks".into()],
            ..Default::default()
        })?;
        let ctx = Context::default();
        setup(&ctx);
        let mut finder = Finder {
            query: "импорт".into(),
            ..Default::default()
        };
        finder.update_results(&db, &[]);
        let text = draw(&ctx, &mut finder);
        for label in [
            "Проверить импорт",
            "10:00",
            "Высокий приоритет",
            "Сверить отчёт",
        ] {
            assert!(text.contains(label), "{text}");
        }
        assert!(!text.contains("@due(") && !text.contains("@p2"));
        assert_eq!(finder.result(0).unwrap().body, body);
        Ok(())
    }

    #[test]
    fn moving_between_files_of_one_entry_drops_the_previous_read() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut files = Vec::new();
        for (name, text) in [("first.log", "FIRST_ONLY"), ("second.log", "SECOND_ONLY")] {
            let path = dir.path().join(name);
            std::fs::write(&path, text)?;
            files.push(Incoming::File(path));
        }
        db.insert(&Draft {
            files,
            ..Default::default()
        })?;
        let ctx = Context::default();
        setup(&ctx);
        let mut finder = Finder {
            query: "log".into(),
            ..Default::default()
        };
        finder.update_results(&db, &[]);
        assert!(draw(&ctx, &mut finder).contains("first.log"));
        finder.step(1);
        assert!(finder.file_preview.is_none());
        let limit = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let text = draw(&ctx, &mut finder);
            assert!(
                text.contains("second.log") && !text.contains("FIRST_ONLY"),
                "{text}"
            );
            if text.contains("SECOND_ONLY") {
                break;
            }
            assert!(Instant::now() < limit, "{text}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(())
    }
}
