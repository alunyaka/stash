//! Attachment browser. A single note can contribute several independently named files.
mod preview;
mod tags;
pub(crate) use tags::FileTags;
pub(super) mod tools;

use super::*;
use crate::store::GalleryItem;
pub(super) use preview::Preview;

const PAGE: usize = 100;

pub(crate) struct Files {
    pub(crate) dialog: Option<tools::Dialog>,
    pub archive: bool,
    pub(crate) exact_tag: bool,
    pub query: String,
    pub format: Option<String>,
    pub formats: Vec<(String, usize)>,
    pub items: Vec<GalleryItem>,
    pub dirty: bool,
    pub limit: usize,
    pub more: bool,
    previous: bool,
    pub(crate) preview: Option<Preview>,
    list_width: Option<f32>,
    wrap: bool,
    reset_query: bool,
    reveal: Option<(i64, usize)>,
    line: Option<usize>,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            dialog: None,
            archive: false,
            exact_tag: false,
            query: String::new(),
            format: None,
            formats: Vec::new(),
            items: Vec::new(),
            dirty: true,
            limit: PAGE,
            more: false,
            previous: false,
            preview: None,
            list_width: None,
            wrap: true,
            reset_query: false,
            reveal: None,
            line: None,
        }
    }
}

impl Files {
    pub(crate) fn current_file(&self) -> Option<crate::store::links::Target> {
        if self.archive {
            return None;
        }
        if let Some((id, pos)) = self.reveal {
            return Some(crate::store::links::Target::File(id, pos));
        }
        let current = self.items.get(self.preview.as_ref()?.index)?;
        Some(crate::store::links::Target::File(
            current.entry_id,
            current.position,
        ))
    }

    pub(crate) fn show_target(&mut self, id: i64, pos: usize) {
        // Keep counts for repeated links into the same active shelf. A catalog
        // change invalidates these just as it does for the normal file list.
        let cached = !self.archive && !self.dirty;
        let formats = std::mem::take(&mut self.formats);
        *self = Self {
            reveal: Some((id, pos)),
            dirty: !cached,
            formats: if cached { formats } else { Vec::new() },
            ..Self::default()
        };
    }

    /// One-based line number for a pending file navigation. Zero clears it.
    pub(crate) fn jump_to_line(&mut self, line: usize) {
        self.line = (line > 0).then_some(line);
    }

    pub(crate) fn set_query(&mut self, query: String) {
        self.query = query;
        self.exact_tag = false;
        self.reset_query = true;
    }

    fn refresh_formats(&mut self, db: &crate::store::Store) -> anyhow::Result<()> {
        self.formats = db.file_formats(self.archive)?;
        // A change of shelf, or removal of the last file of a kind, must not
        // leave a stale, invisible filter on the remaining files.
        if let Some(selected) = &self.format {
            if !self.formats.iter().any(|(name, _)| name == selected) {
                self.format = None;
            }
        }
        Ok(())
    }

    fn reset_page(&mut self) {
        self.limit = PAGE;
        self.previous = false;
        self.reveal = None;
        self.line = None;
    }

    fn prepend(&mut self, db: &crate::store::Store) -> anyhow::Result<usize> {
        let Some(first) = self.items.first() else {
            return Ok(0);
        };
        let mut earlier = db.files_before((first.entry_id, first.position), PAGE + 1)?;
        self.previous = earlier.len() > PAGE;
        earlier.truncate(PAGE);
        earlier.reverse();
        let added = earlier.len();
        self.items.splice(0..0, earlier);
        self.limit += added;
        if let Some(preview) = &mut self.preview {
            preview.index += added;
        }
        Ok(added)
    }

    fn refresh_items(&mut self, db: &crate::store::Store, extend: bool) -> anyhow::Result<()> {
        let plain = !self.archive && self.query.trim().is_empty() && self.format.is_none();
        let large = self.formats.iter().map(|(_, count)| count).sum::<usize>() > PAGE;
        if let Some(target) = self.reveal.filter(|_| plain && large) {
            // Reserve room on either side of the destination. The closest
            // preceding row is returned first, so reverse only that half.
            let mut page = db.files_before(target, PAGE / 2 + 1)?;
            self.previous = page.len() > PAGE / 2;
            page.truncate(PAGE / 2);
            page.reverse();
            let rest = db.files_from(target, PAGE + 1 - page.len())?;
            if !rest
                .first()
                .is_some_and(|item| (item.entry_id, item.position) == target)
            {
                self.reveal = None;
                self.line = None;
            }
            page.extend(rest);
            self.items = page;
        } else if let Some(last) = self.items.last().filter(|_| plain && extend) {
            let from = (last.entry_id, last.position + 1);
            self.items.extend(db.files_from(from, PAGE + 1)?);
        } else if let Some(first) = self.items.first().filter(|_| plain && self.previous) {
            // Preserve a deep window across renames and background captures.
            let from = (first.entry_id, first.position);
            self.items = db.files_from(from, self.limit + 1)?;
            if self.items.is_empty() {
                self.reset_page();
                self.items = db.file_library("", false, None, PAGE + 1)?;
            }
        } else {
            self.previous = false;
            self.items = db.file_library_scoped(
                &self.query,
                self.archive,
                self.format.as_deref(),
                self.limit + 1,
                !self.exact_tag,
            )?;
        }
        self.more = self.items.len() > self.limit;
        self.items.truncate(self.limit);
        // The internal path stays stable across display-name edits. Resolve it
        // only on a query refresh, never scan the whole library on a repaint.
        if let Some(preview) = &mut self.preview {
            if let Some(index) = self
                .items
                .iter()
                .position(|item| item.file.path == preview.path)
            {
                preview.index = index;
            } else {
                self.preview = None;
            }
        }
        Ok(())
    }

    fn header(&mut self, ui: &mut Ui, focus: &mut bool, c: Palette) -> (bool, bool) {
        let mut gallery = false;
        let mut reset = std::mem::take(&mut self.reset_query)
            || *focus && self.items.is_empty() && self.reveal.is_none();
        ui.horizontal(|ui| {
            ui.label(bold("Файлы", 24.).color(c.ink));
            gallery = tool(ui, icon::IMAGES, "Галерея изображений", c.muted).clicked();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (title, archive) in [("Архив", true), ("Записи", false)] {
                    let current = self.archive == archive;
                    if tab_button(ui, title, current).clicked() && !current {
                        self.archive = archive;
                        self.format = None;
                        self.dirty = true;
                        reset = true;
                    }
                }
            });
        });
        ui.add_space(10.);
        Frame::new()
            .fill(c.pale)
            .corner_radius(11)
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::MAGNIFYING_GLASS)
                            .size(19.)
                            .color(c.muted),
                    );
                    let search = ui.add_sized(
                        [ui.available_width() - 32., 23.],
                        TextEdit::singleline(&mut self.query)
                            .id(Id::new("files-search"))
                            .frame(false)
                            .hint_text("Поиск по имени файла, названию записи и #тегам"),
                    );
                    reset |= search.changed();
                    if search.changed() {
                        self.exact_tag = false;
                    }
                    if !self.query.is_empty()
                        && small_tool(ui, icon::X, "Очистить поиск", c.muted).clicked()
                    {
                        self.query.clear();
                        *focus = true;
                        reset = true;
                    }
                    if std::mem::take(focus) {
                        search.request_focus();
                    }
                });
            });
        (reset, gallery)
    }

    fn filters(&mut self, ui: &mut Ui) -> bool {
        if self.formats.is_empty() {
            return false;
        }
        let total = self.formats.iter().map(|(_, n)| n).sum::<usize>();
        let mut changed = false;
        // Limit the strip to two lines even in a library with many formats.
        ScrollArea::vertical()
            .id_salt(("file-formats", self.archive))
            .max_height(72.)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(3., 3.);
                ui.horizontal_wrapped(|ui| {
                    // Put the buttons directly in the wrapping layout; a separate
                    // Ui scope per button cannot wrap to the next row as a unit.
                    let c = palette(ui.ctx());
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    ui.visuals_mut().selection.bg_fill = c.selected;
                    let chip = |ui: &mut Ui, label: String, active: bool| {
                        let ink = if active { c.accent } else { c.ink };
                        ui.add(
                            Button::new(RichText::new(label).color(ink).size(14.))
                                .min_size(vec2(0., 32.))
                                .wrap_mode(TextWrapMode::Extend)
                                .selected(active)
                                .stroke(Stroke::NONE)
                                .corner_radius(9),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                    };
                    if chip(ui, format!("Все  {total}"), self.format.is_none()).clicked() {
                        changed = self.format.take().is_some();
                    }
                    for (name, count) in &self.formats {
                        let label = if name.is_empty() {
                            "Без расширения"
                        } else {
                            name.as_str()
                        };
                        let active = self.format.as_ref() == Some(name);
                        let mut short: String = label.chars().take(18).collect();
                        if short.len() < label.len() {
                            short.push('…');
                        }
                        if chip(ui, format!("{short}  {count}"), active)
                            .on_hover_text(label)
                            .clicked()
                            && !active
                        {
                            self.format = Some(name.clone());
                            changed = true;
                        }
                    }
                });
            });
        changed
    }

    fn empty(&self, ui: &mut Ui, c: Palette) {
        let (title, hint) = if !self.query.trim().is_empty() {
            ("Файлы не найдены", "Попробуйте другой запрос или формат")
        } else if self.archive {
            (
                "В архиве нет файлов",
                "Здесь появятся вложения из архивных записей",
            )
        } else {
            (
                "Пока нет файлов",
                "Добавьте файл или снимок экрана в запись",
            )
        };
        ui.add_space(ui.available_height() * 0.25);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(icon::FILES).size(46.).color(c.muted));
            ui.label(bold(title, 18.).color(c.ink));
            ui.label(small(hint).color(c.muted));
        });
    }
}

#[derive(Clone, Copy)]
enum Action {
    Source,
    Links,
    Rename,
    Tags,
    Parent,
    Reveal,
    Image,
    Preview,
    #[cfg(windows)]
    Save,
}

impl Action {
    fn apply(self, app: &mut App, ctx: &Context, index: usize) {
        let item = &app.file_browser.items[index];
        let target = crate::store::links::Target::File(item.entry_id, item.position);
        if matches!(self, Self::Preview | Self::Image) && !app.file_browser.archive {
            app.visit(target);
        }
        let item = &app.file_browser.items[index];
        match self {
            Self::Source => {
                let path = app
                    .db
                    .lock()
                    .unwrap()
                    .file_source(item.entry_id, item.position);
                match path {
                    Ok(Some(path)) => app.sources.show_file(item, path),
                    Ok(None) => app.say("Исходный путь не сохранялся"),
                    Err(e) => app.error(e),
                }
            }
            Self::Links if app.file_browser.archive => {
                app.say("Для работы со ссылками верните запись из архива")
            }
            Self::Links => links::show(
                ctx,
                crate::store::links::Target::File(item.entry_id, item.position),
            ),
            Self::Tags => {
                if !app.moving() && !app.editing() && app.confirm.is_none() {
                    app.confirm = Some(Confirm::FileTags(FileTags::new(item)));
                }
            }
            Self::Rename => {
                let file = item.file.clone();
                app.begin_rename_file(item.entry_id, item.position, &file);
            }
            Self::Parent => app.open_parent_note(item.entry_id, app.file_browser.archive),
            Self::Image => app.viewer = Some(Viewer::new(ctx, vec![item.clone()].into(), 0, false)),
            Self::Preview => {
                app.file_browser.preview = Some(Preview::open(ctx, index, &item.file));
                ctx.request_repaint();
            }
            Self::Reveal => {
                if let Err(err) = attachment::reveal(&item.file.path) {
                    app.error(err);
                }
            }
            #[cfg(windows)]
            Self::Save => {
                if let Err(err) = attachment::save_copy(&item.file) {
                    app.error(err);
                }
            }
        }
    }
}

const ACTIONS: &[(Action, &str, &str)] = &[
    (Action::Rename, icon::PENCIL, "Переименовать"),
    (Action::Parent, icon::ARROW_UP_RIGHT, "Открыть запись"),
    (Action::Tags, icon::TAG, "Теги файла"),
    (Action::Links, icon::LINK, "Ссылки и обратные ссылки"),
    (Action::Reveal, icon::FOLDER_OPEN, "Показать в папке"),
    #[cfg(windows)]
    (Action::Save, icon::ARROW_LINE_DOWN, "Сохранить копию как…"),
];

fn glyph(format: &str) -> &'static str {
    match format {
        "PDF" => icon::FILE_PDF,
        "ZIP" | "RAR" | "7Z" | "GZ" | "TAR" => icon::FILE_ARCHIVE,
        "CSV" => icon::FILE_CSV,
        "XLS" | "XLSX" => icon::FILE_XLS,
        "DOC" | "DOCX" => icon::FILE_DOC,
        "PPT" | "PPTX" => icon::FILE_PPT,
        "MD" => icon::FILE_MD,
        "TXT" => icon::FILE_TXT,
        "PY" => icon::FILE_PY,
        "SQL" => icon::FILE_SQL,
        "RS" => icon::FILE_RS,
        "JS" => icon::FILE_JS,
        "TS" => icon::FILE_TS,
        "HTML" => icon::FILE_HTML,
        "MP3" | "FLAC" | "WAV" | "OGG" => icon::FILE_AUDIO,
        "MP4" | "AVI" | "MOV" | "MKV" | "WEBM" => icon::FILE_VIDEO,
        "YAR" | "YARA" | "JSON" | "XML" | "SH" | "PS1" | "GO" => icon::FILE_CODE,
        _ => icon::FILE_TEXT,
    }
}

const HEIGHT: f32 = 68.;

fn row(
    ui: &mut Ui,
    item: &GalleryItem,
    thumbs: &mut Thumbnails,
    selected: bool,
    c: Palette,
) -> (Response, Option<Action>) {
    let mut action = None;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let file = &item.file;
    let image = crate::store::is_image(&file.name);
    let format = crate::store::file_format(&file.name);
    // Keep the shortcut to the parent even in the narrowest column. The
    // context menu always has all the actions.
    let actions = if area.width() < 268. {
        &ACTIONS[1..2]
    } else if area.width() < 328. {
        &ACTIONS[..2]
    } else if area.width() < 512. {
        &ACTIONS[..3]
    } else {
        ACTIONS
    };
    let buttons = Rect::from_min_max(
        pos2(area.right() - 36. * actions.len() as f32 - 8., area.top()),
        area.right_bottom() - vec2(8., 0.),
    );
    let id = Id::new(("file-row", item.entry_id, item.position));
    let body = Rect::from_min_max(area.min, buttons.left_bottom());
    let response = ui.interact(body, id, attachment::file_sense());
    attachment::drag(&response, file);
    if response.clicked() {
        action = Some(if image {
            Action::Image
        } else if preview::is_binary_format(&format) {
            Action::Parent
        } else {
            Action::Preview
        });
    }
    let hover = hover_amount(
        ui,
        id,
        ui.rect_contains_pointer(area) || response.has_focus(),
    );
    let p = ui.painter();
    p.rect_filled(
        area.shrink2(vec2(0., 2.)),
        10,
        if selected {
            c.selected
        } else {
            theme::mix(c.panel, c.hover, (100. * hover) as u32)
        },
    );
    let badge = Rect::from_center_size(area.left_center() + vec2(30., 0.), Vec2::splat(40.));
    if image {
        list::thumbnail(ui, badge, thumbs.texture(ui.ctx(), &file.path), c);
    } else {
        p.rect_filled(badge, 9, c.tint);
        p.text(
            badge.center(),
            Align2::CENTER_CENTER,
            glyph(&format),
            FontId::proportional(25.),
            c.accent,
        );
    }
    let left = badge.right() + 12.;
    let right = body.right() - 10.;
    let line = Rect::from_min_max(pos2(left, area.top() + 10.), pos2(right, area.top() + 34.));
    list::line(p, line, &file.name, bold_font(15.5), c.ink);
    let kind = if format.is_empty() {
        "Без расширения"
    } else {
        &format
    };
    let size = attachment::size(file.size);
    let mut meta = if line.width() < 122. || (format.is_empty() && line.width() < 192.) {
        size
    } else {
        format!("{kind}   ·   {size}")
    };
    let own_tags = tags::summary(item);
    if !own_tags.is_empty() {
        meta = format!("{own_tags}   ·   {meta}");
    }
    if line.width() >= 260. {
        meta.push_str(&format!("   ·   {}", list::date(item.created_at)));
        if !item.title.is_empty() {
            meta.push_str(&format!("     {}  {}", icon::NOTE, item.title));
        }
    }
    list::line(
        p,
        line.translate(vec2(0., 22.)),
        &meta,
        FontId::proportional(13.),
        c.muted,
    );
    p.hline(
        left..=area.right() - 10.,
        area.bottom(),
        Stroke::new(1_f32, c.line),
    );
    let response = response
        .on_hover_cursor(if image {
            CursorIcon::ZoomIn
        } else {
            CursorIcon::PointingHand
        })
        .on_hover_text(if own_tags.is_empty() {
            attachment::hint(&file.name)
        } else {
            format!("{}\n{own_tags}", attachment::hint(&file.name))
        });

    ui.scope_builder(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(buttons)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            for &(choice, glyph, label) in actions {
                if tool(ui, glyph, label, c.muted).clicked() {
                    action = Some(choice);
                }
            }
        },
    );
    (response, action)
}

fn menu_items(manager: &mut menu::MenuRootManager, response: &Response) -> Option<Action> {
    let mut action = None;
    menu::MenuRoot::context_click_interaction(response, manager);
    manager.show(response, |ui| {
        ui.set_min_width(184.);
        for &(choice, glyph, label) in
            ACTIONS
                .iter()
                .chain(&[(Action::Source, icon::INFO, "Источник файла")])
        {
            if ui
                .add(Button::new(format!("{glyph}   {label}")).min_size(vec2(184., 32.)))
                .clicked()
            {
                action = Some(choice);
                ui.close_menu();
            }
        }
    });
    action
}

pub(super) fn board(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    let mut menu_shown = false;
    let mut action = None;
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(c.panel)
                .inner_margin(Margin::symmetric(24, 18)),
        )
        .show(ctx, |ui| {
            if app.moving() {
                return;
            }
            let files = &mut app.file_browser;
            let (mut reset, gallery) = files.header(ui, &mut app.focus, c);
            if gallery {
                app.open_gallery();
                return;
            }
            let dirty = std::mem::take(&mut files.dirty);
            if dirty {
                let result = files.refresh_formats(&app.db.lock().unwrap());
                if let Err(err) = result {
                    files.formats.clear();
                    files.items.clear();
                    files.preview = None;
                    files.more = false;
                    files.reset_page();
                    app.error(err);
                    return;
                }
            }
            reset |= files.filters(ui);
            if reset {
                files.reset_page();
            }
            let extend = !dirty && !reset && files.more && files.items.len() < files.limit;
            if dirty || reset || files.reveal.is_some() || extend {
                let result = files.refresh_items(&app.db.lock().unwrap(), extend);
                if let Err(err) = result {
                    files.items.clear();
                    files.preview = None;
                    files.more = false;
                    files.reset_page();
                    app.error(err);
                    return;
                }
            }
            if files.items.is_empty() {
                files.reset_page();
                files.empty(ui, c);
                return;
            }
            let mut jump = None;
            if files.previous && compact_button(ui, "↑  Предыдущие файлы").clicked()
            {
                let result = files.prepend(&app.db.lock().unwrap());
                match result {
                    Ok(added) => jump = Some(added.saturating_sub(1)),
                    Err(err) => {
                        app.error(err);
                        return;
                    }
                }
            }
            if let Some((id, pos)) = files.reveal.take() {
                if let Some(index) = files
                    .items
                    .iter()
                    .position(|i| i.entry_id == id && i.position == pos)
                {
                    let item = &files.items[index];
                    if crate::store::is_image(&item.file.name) {
                        action = Some((Action::Image, index));
                    } else {
                        let mut preview = Preview::open(ctx, index, &item.file);
                        preview.lines.request = files.line.take();
                        files.preview = Some(preview);
                    }
                    jump = Some(index);
                }
            }
            let mut bounds = ui.available_rect_before_wrap();
            if let Some(preview) = &mut files.preview {
                let mut pane = preview::split(ui, &mut bounds, &mut files.list_width, c);
                let item = &files.items[preview.index];
                let target = crate::store::links::Target::File(item.entry_id, item.position);
                if !preview.binary {
                    preview.lines.bookmarks(&app.db, target, &item.file);
                }
                app.sources.file_button(&mut pane, &app.db, item);
                if preview.show(&mut pane, &item.file, &mut files.wrap, c, target) {
                    files.preview = None;
                    ctx.request_repaint();
                } else if !preview.binary {
                    preview.lines.bookmarks(&app.db, target, &item.file);
                }
            }
            let mut list = ui.new_child(UiBuilder::new().id_salt("files-list").max_rect(bounds));
            list.shrink_clip_rect(bounds);
            let mut area = ScrollArea::vertical()
                .id_salt("file-library")
                .auto_shrink([false, false]);
            if let Some(i) = jump {
                area = area
                    .vertical_scroll_offset((i as f32 * HEIGHT - bounds.height() * 0.4).max(0.));
            } else if reset {
                area = area.vertical_scroll_offset(0.);
            }
            list.spacing_mut().item_spacing.y = 0.;
            area.show_rows(&mut list, HEIGHT, files.items.len(), |ui, range| {
                if range.end == files.items.len() && files.more {
                    files.limit += PAGE;
                    ctx.request_repaint();
                }
                for i in range {
                    let item = &files.items[i];
                    let current = files.preview.as_ref().is_some_and(|p| p.index == i);
                    let (response, mut selected) = row(ui, item, &mut app.thumbnails, current, c);
                    if response.secondary_clicked()
                        || app.note_menu.as_ref().is_some_and(|m| m.id == response.id)
                    {
                        selected = menu_items(&mut app.note_menu, &response).or(selected);
                        menu_shown |= app.note_menu.is_some();
                    }
                    if let Some(choice) = selected {
                        action = Some((choice, i));
                    }
                }
            });
        });
    if !menu_shown {
        app.note_menu.take();
    }
    if let Some((choice, index)) = action {
        choice.apply(app, ctx, index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_file_link_opens_one_page_then_keeps_its_preview_during_paging() -> anyhow::Result<()> {
        use crate::store::{links::Target, Draft, Incoming, Store};
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let zip = dir.path().join("archive.zip");
        std::fs::write(&zip, [1])?;
        let id = db.insert(&Draft {
            files: vec![Incoming::File(zip); PAGE * 3 + 2],
            ..Default::default()
        })?;
        let newest = db.insert(&Draft {
            body: "Последняя".into(),
            files: vec![Incoming::Png(vec![1])],
            ..Default::default()
        })?;
        let ctx = Context::default();
        let mut app = App::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            db,
            stash::location::Location::new(dir.path())?,
        );
        let target = Target::File(id, 180);
        app.open_target(target);
        let frame = |app: &mut App, events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 700.))),
                    events,
                    ..Default::default()
                },
                |ctx| board(app, ctx),
            )
        };
        let out = frame(&mut app, vec![]);
        assert_eq!(app.file_browser.items.len(), PAGE);
        assert!(app.file_browser.previous && app.file_browser.more);
        assert!(app.file_browser.preview.as_ref().unwrap().binary);
        assert_eq!(app.file_browser.current_file(), Some(target));
        let pos = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.text().contains("Предыдущие файлы") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("previous page button");
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        let files = &mut app.file_browser;
        assert_eq!(files.items.len(), 2 * PAGE);
        assert!(files.previous && files.more);
        assert_eq!(files.current_file(), Some(target));
        {
            let db = app.db.lock().unwrap();
            files.limit += PAGE;
            files.refresh_items(&db, true)?;
            assert!(!files.more);
            assert_eq!(files.items.last().unwrap().position, 3 * PAGE + 1);
            files.refresh_items(&db, false)?;
            assert_eq!(files.current_file(), Some(target));
            files.prepend(&db)?;
            assert!(!files.previous);
            assert_eq!(files.items[0].entry_id, newest);
            assert!(files.items[1..]
                .iter()
                .enumerate()
                .all(|(index, item)| item.entry_id == id && item.position == index));
        }
        assert_eq!(files.current_file(), Some(target));
        app.open_target(target);
        frame(&mut app, vec![]);
        assert_eq!(app.file_browser.items.len(), PAGE);
        assert!(app.file_browser.previous);
        app.file_browser.set_query("последняя".into());
        frame(&mut app, vec![]);
        assert_eq!(app.file_browser.items.len(), 1);
        assert_eq!(app.file_browser.items[0].entry_id, newest);
        assert!(app.file_browser.preview.is_none() && !app.file_browser.previous);
        Ok(())
    }

    #[test]
    fn format_strip_scrolls_without_moving_the_file_list() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut files = Files {
            formats: (0..40).map(|i| (format!("TYPE{i}"), 1)).collect(),
            ..Default::default()
        };
        let mut frame = |events| {
            let mut list_top = 0.;
            let output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 400.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        files.filters(ui);
                        list_top = ui.cursor().top();
                    });
                },
            );
            let last = output.shapes.iter().find_map(|item| match &item.shape {
                Shape::Text(t) if t.galley.text() == "TYPE39  1" => {
                    let pos = t.pos + t.galley.size() * 0.5;
                    item.clip_rect.contains(pos).then_some(pos)
                }
                _ => None,
            });
            (list_top, last)
        };
        let (top, last) = frame(vec![]);
        assert!(top <= 90. && last.is_none());
        let (_, last) = frame(vec![
            Event::PointerMoved(pos2(100., 30.)),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0., -1000.),
                modifiers: Modifiers::NONE,
            },
        ]);
        let mut last = last;
        for _ in 0..16 {
            let (new_top, visible) = frame(vec![]);
            assert_eq!(new_top, top);
            last = last.or(visible);
        }
        let pos = last.expect("last format visible after scrolling");
        for pressed in [true, false] {
            frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        assert_eq!(files.format.as_deref(), Some("TYPE39"));
    }

    #[test]
    fn rename_tool_targets_only_its_row_at_minimum_width() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let file = crate::store::Attachment {
            name: "очень длинное имя файла ".repeat(20) + ".log",
            path: Default::default(),
            size: 512,
            width_pct: None,
        };
        let mut thumbs = Thumbnails::default();
        let mut frame = |events| {
            let mut target = Pos2::ZERO;
            let mut action = None;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 400.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let mut prev: Option<Rect> = None;
                        for position in 0..3 {
                            let item = GalleryItem {
                                entry_id: 1,
                                position,
                                file: file.clone(),
                                created_at: 0,
                                title: "Запись".to_owned(),
                                tags: Vec::new(),
                            };
                            let (r, choice) = row(ui, &item, &mut thumbs, false, palette(ctx));
                            if let Some(rect) = prev {
                                assert_eq!(r.rect.top() - rect.top(), HEIGHT);
                            }
                            prev = Some(r.rect);
                            if position == 1 {
                                target = r.rect.right_center() + vec2(16., 0.);
                            }
                            if let Some(choice) = choice {
                                action = Some((position, choice));
                            }
                        }
                    });
                },
            );
            (target, action)
        };
        let (pos, _) = frame(vec![]);
        let click = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), click(true)]);
        let (_, action) = frame(vec![click(false)]);
        assert!(matches!(action, Some((1, Action::Rename))));
    }
}
