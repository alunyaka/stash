//! Bounded, cancellable context view. The worker pauses when the current
//! result page is full. A previous page can be reconstructed by rescanning.
use super::*;
use regex::Regex;
use std::{collections::VecDeque, ops::Range, sync::mpsc};

const PAGE: usize = 2000;
const PREVIEW: usize = 512;

#[derive(Debug)]
struct Row {
    number: usize,
    text: String,
    mark: Option<Range<usize>>,
}

impl Row {
    fn new(number: usize, text: &str, hit: Option<Range<usize>>) -> Self {
        let start = hit
            .as_ref()
            .map_or(0, |h| h.start.saturating_sub(PREVIEW / 3));
        let mut start = start;
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (start + PREVIEW).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let left = if start == 0 { "" } else { "…" };
        let right = if end == text.len() { "" } else { "…" };
        let mark =
            hit.map(|h| (left.len() + h.start - start)..(left.len() + h.end.min(end) - start));
        Self {
            number,
            text: format!("{left}{}{right}", &text[start..end]),
            mark,
        }
    }
}

fn scan(
    file: &Attachment,
    regex: &Regex,
    before: usize,
    after: usize,
    mut emit: impl FnMut(Option<Row>) -> bool,
) -> anyhow::Result<()> {
    let mut previous = VecDeque::new();
    let mut following = 0;
    let mut number = 0;
    expressions::groups(file, |text, _| {
        for line in text.split_terminator('\n') {
            number += 1;
            let hit = regex
                .find_iter(line)
                .find(|m| !m.is_empty())
                .map(|m| m.range());
            if hit.is_some() {
                while let Some(row) = previous.pop_front() {
                    if !emit(Some(row)) {
                        return false;
                    }
                }
                following = after;
            } else if following > 0 {
                following -= 1;
            } else {
                if before > 0 {
                    if previous.len() >= before {
                        previous.pop_front();
                    }
                    previous.push_back(Row::new(number, line, None));
                }
                continue;
            }
            if !emit(Some(Row::new(number, line, hit))) {
                return false;
            }
        }
        // Also notice cancellation on pages with no results.
        emit(None)
    })
}

pub(super) struct Filter {
    rx: mpsc::Receiver<Result<Option<Row>, String>>,
    rows: VecDeque<Row>,
    done: bool,
    base: usize,
    error: Option<String>,
    reset_scroll: bool,
}

impl Filter {
    pub fn start(
        file: &Attachment,
        regex: Regex,
        before: usize,
        after: usize,
        skip: usize,
    ) -> Self {
        let (tx, rx) = mpsc::sync_channel(256);
        let file = file.clone();
        let worker = std::thread::Builder::new()
            .name("stash-log-filter".into())
            .spawn(move || {
                let mut remaining = skip;
                let result = scan(&file, &regex, before, after, |row| {
                    if remaining > 0 && row.is_some() {
                        remaining -= 1;
                        return true;
                    }
                    tx.send(Ok(row)).is_ok()
                });
                if let Err(e) = result {
                    let _ = tx.send(Err(e.to_string()));
                }
            });
        Self {
            rx,
            rows: VecDeque::new(),
            done: false,
            base: skip,
            error: worker.err().map(|e| e.to_string()),
            reset_scroll: true,
        }
    }

    pub fn refresh(&mut self, ctx: &Context) -> String {
        for _ in 0..512 {
            if self.rows.len() > PAGE || self.done {
                break;
            }
            match self.rx.try_recv() {
                Ok(Ok(Some(row))) => self.rows.push_back(row),
                Ok(Ok(None)) => (),
                Ok(Err(err)) => self.error = Some(err),
                Err(mpsc::TryRecvError::Disconnected) => self.done = true,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if !self.done && self.rows.len() <= PAGE {
            ctx.request_repaint_after(Duration::from_millis(32));
        }
        if self.rows.is_empty() {
            if self.done {
                "Не найдено".into()
            } else {
                "Поиск…".into()
            }
        } else {
            format!(
                "{}–{}",
                self.base + 1,
                self.base + self.rows.len().min(PAGE)
            )
        }
    }

    pub fn show(&mut self, ui: &mut Ui, c: Palette) -> Option<Jump> {
        let mut result = None;
        ui.horizontal(|ui| {
            if self.base > 0
                && small_tool(ui, icon::CARET_LEFT, "Предыдущие строки", c.muted).clicked()
            {
                result = Some(Jump::Previous(self.base - PAGE));
            }
            if self.rows.len() > PAGE
                && small_tool(ui, icon::CARET_RIGHT, "Следующие строки", c.muted).clicked()
            {
                self.rows.drain(..PAGE);
                self.base += PAGE;
                self.reset_scroll = true;
                ui.ctx().request_repaint();
            }
            ui.add(
                Label::new(small("Номер строки открывает её в файле").color(c.muted)).truncate(),
            );
        });
        if let Some(message) = &self.error {
            ui.label(small(message).color(c.red));
        }
        let font = fonts::code(ui.ctx(), 14.);
        let height = ui.fonts(|fonts| fonts.row_height(&font)).max(21.);
        let mut scroll = ScrollArea::both()
            .id_salt("filter-lines")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) {
            scroll = scroll.scroll_offset(Vec2::ZERO);
        }
        scroll.show_rows(ui, height, self.rows.len().min(PAGE), |ui, range| {
            for i in range {
                let row = &self.rows[i];
                let color = if row.mark.is_some() {
                    c.accent
                } else {
                    c.muted
                };
                ui.horizontal(|ui| {
                    ui.set_height(height);
                    let label = RichText::new(format!("{:>6}", row.number))
                        .monospace()
                        .color(color);
                    if ui
                        .add(Label::new(label).sense(Sense::click()).selectable(false))
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Открыть в файле")
                        .clicked()
                    {
                        result = Some(Jump::Line(row.number));
                    }
                    let mut job = LayoutJob::default();
                    let format = TextFormat {
                        font_id: font.clone(),
                        color: c.ink,
                        ..Default::default()
                    };
                    if let Some(mark) = row.mark.clone() {
                        job.append(&row.text[..mark.start], 0., format.clone());
                        job.append(
                            &row.text[mark.clone()],
                            0.,
                            TextFormat {
                                background: theme::mix(c.pale, c.gold, 36),
                                ..format.clone()
                            },
                        );
                        job.append(&row.text[mark.end..], 0., format);
                    } else {
                        job.append(&row.text, 0., format);
                    }
                    crate::ui::fragments::label(ui, Label::new(job).extend(), Some(row.number));
                });
            }
        });
        result
    }
}

pub(super) enum Jump {
    Line(usize),
    Previous(usize),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_context_matches_merge_without_duplicating_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("0.log");
        let text = "0\r\n1\r\n2\r\nE-4\r\n5\r\nE-6\r\n7\r\n8\r\n9\r\n10\r\nE-11";
        std::fs::write(&path, text).unwrap();
        let file = Attachment {
            path,
            name: "сервер.log".into(),
            size: text.len() as u64,
            width_pct: None,
        };
        let re = expressions::compile(r"^e-\d+$", true).unwrap();
        let mut rows = Vec::new();
        scan(&file, &re, 2, 1, |r| {
            rows.extend(r);
            true
        })
        .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.number).collect::<Vec<_>>(),
            [2, 3, 4, 5, 6, 7, 9, 10, 11]
        );
        assert_eq!(rows.iter().filter(|r| r.mark.is_some()).count(), 3);
        let body = "日".repeat(300) + "цель" + &"я".repeat(500);
        let row = Row::new(1, &body, Some(900..908));
        assert_eq!(&row.text[row.mark.unwrap()], "цель");
    }
}
