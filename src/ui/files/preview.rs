//! Read-only view of one saved attachment. Each request owns its result slot,
//! so closing the pane or switching files also discards any late reply.
mod expressions;
mod filter;
mod find;
mod lines;
pub(super) mod search;
use super::*;
use crate::store::{read_text_page, Attachment, TextPage, TextRequest};
use eframe::egui::text::LayoutJob;
use find::Find;
use markdown::syntax;
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

// Preserve the existing click-through for common binary formats. Other files
// (including extensionless logs) are checked by the reader before display.
pub(super) fn is_binary_format(ext: &str) -> bool {
    const BINARY: &[&str] = &[
        "PDF", "ZIP", "RAR", "7Z", "GZ", "TAR", "XZ", "BZ2", "DOC", "DOCX", "PPT", "PPTX", "XLS",
        "XLSX", "ODT", "ODS", "MP3", "FLAC", "WAV", "OGG", "MP4", "AVI", "MOV", "MKV", "WEBM",
        "EXE", "DLL", "MSI", "DB", "SQLITE", "SQLITE3", "PYC",
    ];
    BINARY.contains(&ext)
}

pub(super) fn split(ui: &mut Ui, list: &mut Rect, width: &mut Option<f32>, c: Palette) -> Ui {
    let max = (list.width() - 312.).max(200.);
    let w = width
        .unwrap_or_else(|| (list.width() * 0.36).min(380.))
        .clamp(200., max);
    let mut right = *list;
    list.set_width(w);
    right.min.x = list.right() + 22.;
    let x = list.right() + 11.;
    let handle = Rect::from_center_size(pos2(x, list.center().y), vec2(12., list.height()));
    let response = ui
        .interact(
            handle,
            ui.id().with("preview-divider"),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(CursorIcon::ResizeHorizontal);
    if response.dragged() {
        *width = Some((w + response.drag_delta().x).clamp(200., max));
    } else if response.double_clicked() {
        *width = None;
        ui.ctx().request_repaint();
    }
    let color = if response.hovered() || response.dragged() {
        c.accent
    } else {
        c.line
    };
    ui.painter()
        .vline(x, list.y_range(), Stroke::new(1_f32, color));
    let mut pane = ui.new_child(UiBuilder::new().id_salt("file-preview").max_rect(right));
    pane.shrink_clip_rect(right);
    pane
}

struct RenderedPage {
    colors: Palette,
    font: FontId,
    language: &'static str,
    job: LayoutJob,
}

#[derive(Default)]
pub(crate) struct Preview {
    pub(in crate::ui) path: PathBuf,
    pub(super) index: usize,
    result: Arc<OnceLock<Result<TextPage, String>>>,
    layout: Option<RenderedPage>,
    reset_scroll: Option<Align>,
    copied: Option<Instant>,
    find: Option<Find>,
    pub(super) lines: lines::Index,
    pub(crate) binary: bool,
}

impl Preview {
    pub(in crate::ui) fn page_text(&self) -> Option<&str> {
        self.result.get()?.as_ref().ok().map(|p| p.text.as_str())
    }

    pub(in crate::ui) fn open(ctx: &Context, index: usize, file: &Attachment) -> Self {
        let mut preview = Self {
            path: file.path.clone(),
            binary: is_binary_format(&crate::store::file_format(&file.name)),
            index,
            ..Default::default()
        };
        // A wiki link can point at an archive, executable or other opaque
        // attachment. Show its metadata without launching or parsing it.
        if !preview.binary {
            preview.load(ctx, file, TextRequest::First);
        }
        preview
    }

    fn load(&mut self, ctx: &Context, file: &Attachment, request: TextRequest) {
        self.layout = None;
        self.copied = None;
        self.reset_scroll = Some(if matches!(request, TextRequest::Last) {
            Align::BOTTOM
        } else {
            Align::TOP
        });
        self.result = Arc::default();
        let result = self.result.clone();
        let file = file.clone();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("stash-preview".into())
            .spawn(move || {
                let _ = result.set(read_text_page(&file, request).map_err(|err| err.to_string()));
                ctx.request_repaint_of(viewport);
            })
        {
            let _ = self.result.set(Err(err.to_string()));
        }
    }

    // Returns true when the user closes the preview.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        file: &Attachment,
        wrap: &mut bool,
        c: Palette,
        target: crate::store::links::Target,
    ) -> bool {
        let page = self.result.get().and_then(|r| r.as_ref().ok());
        let mut close = false;
        let mut toggle_find = false;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 32.),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                close = tool(ui, icon::X, "Закрыть просмотр  (Esc)", c.muted).clicked();
                if let Some(page) = page.filter(|p| !p.text.is_empty()) {
                    let copied = self
                        .copied
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(1200));
                    let hint = if page.start == 0 && page.end == file.size {
                        "Скопировать текст"
                    } else {
                        "Скопировать текст этой страницы"
                    };
                    if tool(
                        ui,
                        if copied { icon::CHECK } else { icon::COPY },
                        hint,
                        c.muted,
                    )
                    .clicked()
                    {
                        ui.ctx().copy_text(page.text.clone());
                        self.copied = Some(Instant::now());
                        ui.ctx().request_repaint_after(Duration::from_millis(1200));
                    }
                    let hint = if *wrap {
                        "Отключить перенос строк"
                    } else {
                        "Включить перенос строк"
                    };
                    if tool(
                        ui,
                        icon::ARROW_BEND_DOWN_LEFT,
                        hint,
                        if *wrap { c.accent } else { c.muted },
                    )
                    .clicked()
                    {
                        *wrap = !*wrap;
                    }
                }
                if links::catalog(ui.ctx()).get(target).is_some()
                    && tool(ui, icon::LINK, "Ссылки и обратные ссылки", c.muted).clicked()
                {
                    links::show(ui.ctx(), target);
                }
                toggle_find = !self.binary
                    && tool(
                        ui,
                        icon::MAGNIFYING_GLASS,
                        "Найти в файле  (Ctrl+F)",
                        if self.find.is_some() {
                            c.accent
                        } else {
                            c.muted
                        },
                    )
                    .clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(bold(&file.name, 17.).color(c.ink)).truncate())
                        .on_hover_text(&file.name);
                });
            },
        );
        if close {
            return true;
        }
        if self.binary {
            ui.label(
                small(format!(
                    "{}  ·  {}",
                    crate::store::file_format(&file.name),
                    attachment::size(file.size)
                ))
                .color(c.muted),
            );
            ui.label(small("Для этого формата нет предпросмотра.").color(c.muted));
            ScrollArea::vertical()
                .id_salt(("file-links", target))
                .show(ui, |ui| {
                    links::related(ui, &links::catalog(ui.ctx()), target, 5)
                });
            return false;
        }
        if self.find.is_none() {
            let index = links::catalog(ui.ctx());
            let count = index.backlinks(target).len() + index.outgoing(target).len();
            if count > 0 && ui.available_height() < 270. {
                if compact_button(ui, format!("{}  Связи  ·  {count}", icon::LINK)).clicked()
                {
                    links::show(ui.ctx(), target);
                }
            } else {
                links::related(ui, &index, target, 1);
            }
        }
        if toggle_find && !self.close_find(ui.ctx()) {
            self.find(ui.ctx());
        }
        if self.find.as_mut().is_some_and(|find| find.bar(ui, file, c)) {
            self.close_find(ui.ctx());
        }
        let page = self.result.get().and_then(|r| r.as_ref().ok());
        let Some(page) = page else {
            ui.add_space(14.);
            if let Some(Err(err)) = self.result.get() {
                ui.colored_label(c.muted, err);
            } else {
                ui.spinner();
            }
            return false;
        };

        if self
            .find
            .as_mut()
            .is_some_and(|find| find.filtered(ui, &mut self.lines, c))
        {
            return false;
        }
        if let Some(request) = self.find.as_ref().and_then(|find| find.jump(page.start)) {
            self.load(ui.ctx(), file, request);
            ui.ctx().request_repaint();
            return false;
        }
        let (lines, jump) = self.lines.update(ui.ctx(), file, page);
        if let Some(offset) = jump {
            self.load(ui.ctx(), file, TextRequest::Next(offset));
            ui.ctx().request_repaint();
            return false;
        }
        let font = fonts::code(ui.ctx(), 14.);
        let language = syntax::file_language(&file.name, &page.text);
        let info = format!(
            "{language}   ·   {}   ·   {}",
            page.encoding,
            attachment::size(file.size)
        );
        ui.horizontal(|ui| {
            self.lines.go_to(ui, c);
            tools::buttons(ui, target);
            ui.add(Label::new(small(info).color(c.muted)).truncate());
        });
        self.lines.status(ui, c, file.size);
        ui.add_space(6.);
        if page.text.is_empty() {
            ui.label(RichText::new("Пустой файл").color(c.muted));
            return false;
        }
        if page.start > 0 || page.end < file.size {
            if let Some(request) = navigation(ui, page, file.size, c) {
                self.load(ui.ctx(), file, request);
                ui.ctx().request_repaint();
                return false;
            }
        }

        if self.layout.as_ref().is_some_and(|cached| {
            cached.colors != c || cached.font != font || cached.language != language
        }) {
            self.layout = None;
        }
        let rendered = self.layout.get_or_insert_with(|| {
            // Only the display copy needs normalised newlines.
            let text = search::display_text(&page.text);
            let job = syntax::highlight_file(language, &text, &c, font.clone());
            RenderedPage {
                colors: c,
                font,
                language,
                job,
            }
        });
        let mut scroll = if *wrap {
            ScrollArea::vertical()
        } else {
            ScrollArea::both()
        }
        .auto_shrink([false, false])
        .animated(false);
        let align = self.reset_scroll.take();
        if align.is_some() {
            scroll = scroll.scroll_offset(Vec2::ZERO);
        }
        let bounds = ui.available_rect_before_wrap();
        ui.painter().rect_filled(bounds, 9, c.pale);
        let inner = bounds.shrink(12.);
        let mut body = ui.new_child(UiBuilder::new().id_salt("contents").max_rect(inner));
        body.shrink_clip_rect(inner);
        scroll.show(&mut body, |ui| {
            let mut rect = ui.available_rect_before_wrap();
            if let Some(lines) = lines {
                rect.min.x += lines::gutter_width(lines.last);
            }
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                let mut job = rendered.job.clone();
                job.wrap.max_width = if *wrap {
                    ui.available_width()
                } else {
                    f32::INFINITY
                };
                let galley = ui.painter().layout_job(job);
                if let Some(lines) = lines {
                    self.lines.paint(ui, lines, &galley, c, target);
                }
                if let Some(find) = &mut self.find {
                    find.paint(ui, page.start, &galley, c);
                }
                let response = fragments::label(ui, Label::new(galley), lines.map(|l| l.first));
                if align == Some(Align::BOTTOM) {
                    let end = Rect::from_min_size(response.rect.left_bottom(), Vec2::ZERO);
                    ui.scroll_to_rect(end, Some(Align::BOTTOM));
                }
            });
        });
        false
    }
}

fn navigation(ui: &mut Ui, page: &TextPage, size: u64, c: Palette) -> Option<TextRequest> {
    let mut request = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        ui.add_enabled_ui(page.start > 0, |ui| {
            if small_tool(ui, icon::CARET_DOUBLE_LEFT, "В начало файла", c.muted).clicked()
            {
                request = Some(TextRequest::First);
            }
            if small_tool(ui, icon::CARET_LEFT, "Предыдущая страница", c.muted).clicked()
            {
                request = Some(TextRequest::Previous(page.start));
            }
        });
        ui.label(small(format!("{} / {}", page.number(), TextPage::count(size))).color(c.ink));
        ui.add_enabled_ui(page.end < size, |ui| {
            if small_tool(ui, icon::CARET_RIGHT, "Следующая страница", c.muted).clicked()
            {
                request = Some(TextRequest::Next(page.end));
            }
            if small_tool(ui, icon::CARET_DOUBLE_RIGHT, "В конец файла", c.muted).clicked()
            {
                request = Some(TextRequest::Last);
            }
        });
    });
    ui.add_space(4.);
    request
}
