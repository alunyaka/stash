//! Page-level line index. Numbered gutters are painted separately from the
//! selectable text, including when a long line wraps or spans several pages.
use super::*;
use crate::store::TextReader;
use crate::store::{links::Target, Store};
use std::{
    collections::BTreeSet,
    sync::{mpsc, Mutex},
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Lines {
    offset: u64,
    end: u64,
    pub first: usize,
    pub last: usize,
    continuation: bool,
    new_line: bool,
}

impl Lines {
    fn new(page: &TextPage, prior: Option<Self>, size: u64) -> Self {
        let first = prior.map_or(1, |p| p.last + usize::from(p.new_line));
        let text = search::display_text(&page.text);
        let new_line = text.ends_with('\n');
        let last = first + text.matches('\n').count() - usize::from(new_line && page.end < size);
        Self {
            offset: page.start,
            end: page.end,
            first,
            last,
            continuation: prior.is_some_and(|p| !p.new_line),
            new_line,
        }
    }
}

#[derive(Default)]
pub(in crate::ui::files) struct Index {
    pages: Vec<Lines>,
    worker: Option<mpsc::Receiver<Result<Lines, String>>>,
    error: Option<String>,
    pub request: Option<usize>,
    pub selected: Option<usize>,
    pub reveal: bool,
    input: Option<String>,
    marks: BTreeSet<usize>,
    loaded: bool,
    toggle: Option<usize>,
    mark_error: Option<String>,
}

impl Index {
    fn start(&mut self, file: &Attachment, until: u64, wanted: usize) {
        let (tx, rx) = mpsc::sync_channel(256);
        let file = file.clone();
        let mut prior = self.pages.last().copied();
        let start = std::thread::Builder::new()
            .name("stash-line-index".into())
            .spawn(move || {
                let mut run = || -> anyhow::Result<()> {
                    let mut reader = TextReader::open(&file)?;
                    loop {
                        let page = reader.read(TextRequest::Next(prior.map_or(0, |p| p.end)))?;
                        let info = Lines::new(&page, prior, file.size);
                        if tx.send(Ok(info)).is_err()
                            || page.end == file.size
                            || (info.offset >= until && info.last >= wanted)
                        {
                            break;
                        }
                        prior = Some(info);
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    let _ = tx.send(Err(e.to_string()));
                }
            });
        match start {
            Ok(_) => self.worker = Some(rx),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    pub(super) fn update(
        &mut self,
        ctx: &Context,
        file: &Attachment,
        page: &TextPage,
    ) -> (Option<Lines>, Option<u64>) {
        if let Some(rx) = &self.worker {
            for _ in 0..1024 {
                match rx.try_recv() {
                    Ok(Ok(lines)) => self.pages.push(lines),
                    Ok(Err(e)) => self.error = Some(e),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.worker = None;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        let end = self.pages.last().map_or(0, |p| p.end);
        if self.worker.is_none() && end == page.start && (end < file.size || self.pages.is_empty())
        {
            self.pages
                .push(Lines::new(page, self.pages.last().copied(), file.size));
        }
        let lines = self
            .pages
            .binary_search_by_key(&page.start, |p| p.offset)
            .ok()
            .map(|i| self.pages[i]);
        if let Some(wanted) = self.request {
            let i = self.pages.partition_point(|p| p.last < wanted);
            if let Some(found) = self.pages.get(i) {
                self.request = None;
                self.selected = Some(wanted);
                self.reveal = true;
                return (lines, (page.start != found.offset).then_some(found.offset));
            }
        }
        if self.worker.is_none()
            && self.error.is_none()
            && (lines.is_none() || self.request.is_some())
            && self.pages.last().is_none_or(|p| p.end < file.size)
        {
            self.start(file, page.start, self.request.unwrap_or_default());
        }
        if self.worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(32));
        }
        (lines, None)
    }

    pub fn bookmarks(&mut self, db: &Mutex<Store>, target: Target, file: &Attachment) {
        if !self.loaded {
            self.loaded = true;
            match db.lock().unwrap().file_bookmarks(target) {
                Ok(marks) => self.marks = marks,
                Err(err) => self.mark_error = Some(err.to_string()),
            }
        }
        if let Some(line) = self.toggle.take() {
            let enabled = !self.marks.contains(&line);
            match db
                .lock()
                .unwrap()
                .set_file_bookmark(target, &file.path, line, enabled)
            {
                Ok(()) => {
                    self.mark_error = None;
                    if enabled {
                        self.marks.insert(line);
                    } else {
                        self.marks.remove(&line);
                    }
                }
                Err(err) => self.mark_error = Some(err.to_string()),
            }
        }
    }

    pub fn cancel_go_to(&mut self, ctx: &Context) -> bool {
        if self.input.take().is_none() {
            return false;
        }
        ctx.memory_mut(|m| m.surrender_focus(Id::new("go-to-file-line")));
        ctx.request_repaint();
        true
    }

    pub fn go_to(&mut self, ui: &mut Ui, c: Palette) {
        if self.input.is_none() {
            let label = if self.marks.is_empty() {
                icon::BOOKMARK_SIMPLE.into()
            } else {
                format!("{} {}", icon::BOOKMARK_SIMPLE, self.marks.len())
            };
            ui.menu_button(label, |ui| {
                ui.label(small("Закладки в файле").color(c.muted));
                if self.marks.is_empty() {
                    ui.label("Нажмите номер строки, чтобы добавить закладку.");
                } else {
                    ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                        for &line in &self.marks {
                            ui.horizontal(|ui| {
                                if ui.button(format!("Строка {line}")).clicked() {
                                    self.request = Some(line);
                                    ui.close_menu();
                                    ui.ctx().request_repaint();
                                }
                                if small_tool(ui, icon::X, "Убрать закладку", c.muted).clicked()
                                {
                                    self.toggle = Some(line);
                                    ui.ctx().request_repaint();
                                }
                            });
                        }
                    });
                }
            })
            .response
            .on_hover_text("Закладки в файле");
        }
        let open = ui.is_enabled() && ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::G))
            || self.input.is_none()
                && small_tool(ui, icon::HASH, "Перейти к строке  (Ctrl+G)", c.muted).clicked();
        if open {
            self.input = Some(String::new());
        }
        if let Some(s) = &mut self.input {
            let r = ui.add(
                TextEdit::singleline(s)
                    // The bookmark menu and # button disappear on the next
                    // frame. Keep keyboard focus despite that layout change.
                    .id(Id::new("go-to-file-line"))
                    .hint_text("Строка")
                    .char_limit(16)
                    .desired_width(88.),
            );
            if open {
                r.request_focus();
            }
            let number = s.trim().parse::<usize>().ok().filter(|n| *n > 0);
            let submit = small_tool(ui, icon::ARROW_BEND_DOWN_LEFT, "Перейти", c.accent).clicked()
                || r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if submit && number.is_some() {
                self.request = number;
                self.input = None;
                ui.ctx().request_repaint();
            } else if small_tool(ui, icon::X, "Отмена", c.muted).clicked() {
                self.input = None;
            }
        }
    }

    pub fn status(&self, ui: &mut Ui, c: Palette, size: u64) {
        if let Some(e) = self.mark_error.as_ref().or(self.error.as_ref()) {
            ui.label(small(e).color(c.red));
        } else if let Some(n) = self.request {
            if self
                .pages
                .last()
                .is_some_and(|page| page.end == size && page.last < n)
            {
                ui.label(small(format!("Строки {n} нет в файле")).color(c.red));
            } else {
                ui.label(small(format!("Ищем строку {n}…")).color(c.muted));
            }
        }
    }

    pub(super) fn paint(
        &mut self,
        ui: &mut Ui,
        lines: Lines,
        galley: &Galley,
        c: Palette,
        target: Target,
    ) {
        let origin = ui.next_widget_position().to_vec2();
        let mut line = lines.first;
        let mut first = true;
        let clip = ui.clip_rect();
        let width = gutter_width(lines.last);
        for row in &galley.rows {
            if line > lines.last {
                break;
            }
            let rect = row.rect.translate(origin);
            let active = self.selected == Some(line);
            if active && self.reveal && first {
                ui.scroll_to_rect(
                    Rect::from_min_size(rect.left_center(), Vec2::ZERO),
                    Some(Align::Center),
                );
                self.reveal = false;
            }
            if rect.bottom() >= clip.top() && rect.top() < clip.bottom() {
                if active {
                    ui.painter().rect_filled(
                        Rect::from_x_y_ranges(clip.x_range(), rect.y_range()),
                        2,
                        theme::mix(c.pale, c.accent, 13),
                    );
                }
                if first {
                    let text = if lines.continuation && line == lines.first {
                        format!("{line}…")
                    } else {
                        line.to_string()
                    };
                    let gutter =
                        Rect::from_x_y_ranges(origin.x - width..=origin.x - 3., rect.y_range());
                    let marked = self.marks.contains(&line);
                    let hint = if marked {
                        "Убрать закладку"
                    } else {
                        "Добавить закладку"
                    };
                    let response = ui
                        .interact(gutter, ui.id().with(("line", line)), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(hint);
                    if response.clicked() {
                        self.toggle = Some(line);
                        ui.ctx().request_repaint();
                    }
                    response.context_menu(|ui| {
                        if ui.button(hint).clicked() {
                            self.toggle = Some(line);
                            ui.close_menu();
                            ui.ctx().request_repaint();
                        }
                        if let Some(item) = links::catalog(ui.ctx()).get(target) {
                            if ui.button("Скопировать ссылку на строку").clicked()
                            {
                                ui.ctx().copy_text(format!("[[{}:{line}]]", item.label));
                                ui.close_menu();
                            }
                        }
                    });
                    if marked || response.hovered() {
                        ui.painter().circle_filled(
                            pos2(gutter.left() + 4., gutter.center().y),
                            3.,
                            if marked { c.accent } else { c.muted },
                        );
                    }
                    ui.painter().text(
                        pos2(origin.x - 10., rect.center().y),
                        Align2::RIGHT_CENTER,
                        text,
                        FontId::monospace(12.),
                        if marked || active || response.hovered() {
                            c.accent
                        } else {
                            c.muted
                        },
                    );
                }
            }
            first = row.ends_with_newline;
            line += usize::from(first);
        }
    }
}

pub(super) fn gutter_width(last: usize) -> f32 {
    last.to_string().len().max(2) as f32 * 8. + 24.
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_index_handles_page_breaks_continuations_and_windows_endings() {
        let mut offset = 0;
        let mut prev = None;
        for (text, first, last) in [
            ("a\r\nb\r\n", 1, 2),
            ("line", 3, 3),
            (" split\nsecond\r", 3, 4),
            ("last\n", 5, 6),
        ] {
            let end = offset + text.len() as u64;
            let info = Lines::new(
                &TextPage {
                    text: text.into(),
                    start: offset,
                    end,
                    encoding: "UTF-8",
                },
                prev,
                if first == 5 { end } else { end + 1 },
            );
            assert_eq!((info.first, info.last), (first, last));
            prev = Some(info);
            offset = end;
        }
    }

    #[test]
    fn programmatic_jump_reads_only_through_the_requested_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("number.log");
        let body = "данные\r\n".repeat(22000);
        std::fs::write(&path, &body).unwrap();
        let file = Attachment {
            path,
            name: "number.log".into(),
            size: body.len() as u64,
            width_pct: None,
        };
        let page = read_text_page(&file, TextRequest::First).unwrap();
        let ctx = Context::default();
        let mut index = Index {
            request: Some(7900),
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (_, jump) = index.update(&ctx, &file, &page);
            if let Some(offset) = jump {
                let p = read_text_page(&file, TextRequest::Next(offset)).unwrap();
                let (Some(info), None) = index.update(&ctx, &file, &p) else {
                    panic!()
                };
                assert!(info.first <= 7900 && info.last >= 7900);
                assert_eq!(index.selected, Some(7900));
                assert!(info.end < file.size);
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}
