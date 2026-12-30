mod autosave;
pub(crate) mod backups;
pub(crate) mod imports;
mod live;
mod undo;
use undo::Undo;
mod navigation;
#[cfg(windows)]
mod recognition;
mod shelves;
pub(crate) mod triage;
pub(crate) use navigation::Origin;

use crate::{
    store::{Catalog, Draft, Entry, Filter, Incoming, SaveTo, ShelfAction, Store, TagMove},
    ui,
};
use eframe::egui::{self, Context, Key, Modifiers, ViewportCommand};
use stash::hotkeys::Bindings;
use stash::location::{Location, SidebarCounters, SourcePrefs};
use stash::store::{query_chunks, query_tokens};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Page {
    List,
    Compose,
    Detail,
    Tag,
    Search,
    Tasks,
    Gallery,
    Files,
}

#[derive(PartialEq, Eq, Clone)]
pub enum Confirm {
    MoveOrMergeTag(TagMove),
    RenameFile(ui::FileRename),
    FileTags(ui::FileTags),
    RenameTag {
        source: String,
        name: String,
        focus: bool,
    },
    DeleteTag(TagMove),
    Icon(ui::IconPicker),
    Delete(Vec<i64>, bool),
    Clear,
    DiscardEdit,
    Quit,
}

const PAGE_SIZE: usize = 100;

// The editor uses a stable entry ID and its own fields. New captures can change
// the result order without changing the target or overwriting the new-note draft.
pub(crate) struct Edit {
    pub original: Entry,
    pub draft: Draft,
    pub tags: String,
    // A checkbox typed midway through an autosave session is not an
    // instruction to remove a task tag that was never in the tag field.
    had_task_tag: bool,
}

impl Edit {
    fn files_changed(&self) -> bool {
        self.draft.files.len() != self.original.files.len() || self.replaces_files()
    }

    fn replaces_files(&self) -> bool {
        self.draft.files.len() < self.original.files.len()
            || self
                .draft
                .files
                .iter()
                .zip(&self.original.files)
                .any(|(input, old)| !matches!(input, Incoming::File(path) if *path == old.path))
    }

    fn dirty(&self) -> bool {
        self.draft.body != self.original.body
            || self.draft.snippet_title != self.original.snippet_title
            || self.draft.starred != self.original.starred
            || self.tags != App::editor_tags(&self.original)
            || self.files_changed()
    }
}

pub struct App {
    autosave: autosave::Autosave,
    pub(crate) live: live::Live,
    undo: Option<Undo>,
    pub(crate) commands: Option<ui::commands::Menu>,
    pub(crate) transform: Option<ui::transforms::Dialog>,
    pub(crate) fragment: Option<ui::fragments::Dialog>,
    pub(crate) tabs: ui::tabs::Tabs,
    pub(crate) db: Arc<Mutex<Store>>,
    pub(crate) location: Location,
    pub(crate) backups: backups::Backups,
    #[cfg(windows)]
    pub(crate) updates: crate::update::Updates,
    root: PathBuf,
    pub(crate) writer: Option<crate::instance::Writer>,
    move_job: Option<JoinHandle<anyhow::Result<Option<String>>>>,
    pub(crate) history: Option<ui::versions::History>,
    pub(crate) template_form: Option<ui::templates::Form>,
    pub settings: ui::Settings,
    pub hotkeys: Bindings,
    pub active_keys: Bindings,
    pub applying_keys: bool,
    key_warnings: Vec<String>,
    pub theme: &'static ui::Preset,
    pub fonts: stash::typography::Fonts,
    pub page: Page,
    pub tasks: ui::TaskView,
    pub(crate) planner: crate::store::planner::Planner,
    pub(crate) articles: HashSet<i64>,
    pub(crate) jump_task: Option<(i64, i64)>,
    pub(crate) overview: ui::tag_overview::Overview,
    pub(crate) index: crate::store::LibraryIndex,
    pub(crate) task_insert: Option<ui::embedded::Insert>,
    pub(crate) links: Arc<crate::store::links::Links>,
    pub(crate) trail: Vec<Origin>,
    pub(crate) future: Vec<Origin>,
    destination: Option<stash::store::links::Target>,
    pub(crate) link_dialog: Option<ui::links::Dialog>,
    pub(crate) reminders: Vec<String>,
    next_reminder: Option<chrono::NaiveDateTime>,
    pub rows: Vec<Entry>,
    pub(crate) row_layout: ui::RowLayout,
    pub selected: usize,
    // The reader has one current row. Checkmarks follow entry IDs independently.
    pub selection: Option<HashSet<i64>>,
    // Shift moves the reader to the other end. Keep the starting note by ID.
    pub(crate) range_anchor: Option<i64>,
    pub query: String,
    pub filter: Filter,
    pub include_nested: bool,
    pub expanded_tags: HashSet<String>,
    pub reveal_tag: Option<String>,
    pub tag_menu: egui::menu::MenuRootManager,
    pub note_menu: egui::menu::MenuRootManager,
    pub(crate) first_row: Option<i64>,
    pub limit: usize,
    pub more: bool,
    pub draft: Draft,
    pub draft_tags: String,
    preset_snippet: Option<String>,
    pub(crate) disable_schedule: bool,
    pub(crate) edit: Option<Edit>,
    pub detail_tags: String,
    pub focus: bool,
    pub scroll: bool,
    pub previews: ui::Previews,
    pub confirm: Option<Confirm>,
    pub notice: Option<(String, Instant)>,
    pub errors: Vec<String>,
    import: Option<(imports::Source, imports::ImportJob)>,
    #[cfg(windows)]
    clip: Option<(
        imports::ImportJob,
        crate::clipper::bridge::Reply,
        SourcePrefs,
    )>,
    #[cfg(windows)]
    clip_dirty: bool,
    pub quick: ui::Quick,
    pub quick_minutes: u32,
    pub(crate) source_prefs: SourcePrefs,
    pub(crate) sources: ui::sources::Sources,
    pub(crate) article_images: Option<(i64, Vec<(usize, String)>)>,
    pub(crate) article: Option<ui::article::Import>,
    pub finder: ui::Finder,
    pub(crate) library_search: ui::search::LibrarySearch,
    pub catalog: Catalog,
    pub(crate) tag_rows: Vec<ui::TagRow>,
    #[cfg(windows)]
    pub(crate) recognition: recognition::Recognition,
    pub(crate) icons: ui::TagIcons,
    pub thumbnails: ui::Thumbnails,
    pub(crate) gallery: ui::Gallery,
    pub(crate) file_browser: ui::Files,
    pub(crate) viewer: Option<ui::Viewer>,
    pub(crate) reader_images: ui::Thumbnails,
    pub edit_tags: bool,
    pub raw_view: bool,
    pub collapsed: bool,
    pub(crate) focus_mode: bool,
    pub(crate) on_top: bool,
    pub(crate) compact_list: bool,
    pub(crate) counters: SidebarCounters,
    pub(crate) review: triage::Review,
    pub(crate) panel_widths: [f32; 2],
    tray: bool,
    hidden: bool,
    #[cfg(windows)]
    hwnd: isize,
    #[cfg(windows)]
    shell: Option<crate::shell::Shell>,
    #[cfg(windows)]
    cleartype: Option<ui::cleartype::Renderer>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, db: Store, location: Location) -> Self {
        ui::setup_with_fonts(&cc.egui_ctx, &location.fonts());
        let theme = ui::by_id(location.theme_id().as_deref().unwrap_or_default());
        theme.apply(&cc.egui_ctx);
        #[cfg(windows)]
        let hwnd = crate::desktop::hwnd(cc);
        let library = db.custom_icons();
        let keys = location.hotkeys();
        let quick_minutes = location.quick_minutes();
        let source_prefs = location.source_prefs();
        let mut quick = ui::Quick::default();
        quick.record_paths = source_prefs.files;
        quick.set_remember_minutes(quick_minutes);
        let mut app = Self {
            focus_mode: false,
            on_top: false,
            compact_list: location.compact_list(),
            counters: location.sidebar_counters(),
            review: Default::default(),
            autosave: Default::default(),
            live: Default::default(),
            undo: None,
            commands: None,
            transform: None,
            fragment: None,
            tabs: Default::default(),
            root: db.root().to_owned(),
            db: Arc::new(Mutex::new(db)),
            panel_widths: location.panel_widths(),
            gallery: ui::Gallery::default(),
            file_browser: ui::Files::default(),
            viewer: None,
            reader_images: ui::Thumbnails::reader(),
            backups: backups::Backups::new(&location),
            #[cfg(windows)]
            updates: crate::update::Updates::new(&location),
            location,
            history: None,
            template_form: None,
            settings: ui::Settings::default(),
            hotkeys: keys.as_ref().copied().unwrap_or_default(),
            active_keys: Bindings::OFF,
            applying_keys: false,
            key_warnings: vec![],
            theme,
            fonts: ui::fonts::current(&cc.egui_ctx).as_ref().clone(),
            writer: None,
            move_job: None,
            page: Page::Tasks,
            planner: Default::default(),
            tasks: ui::TaskView::default(),
            articles: HashSet::new(),
            jump_task: None,
            overview: Default::default(),
            index: Default::default(),
            task_insert: None,
            links: Arc::default(),
            trail: vec![],
            future: vec![],
            destination: None,
            link_dialog: None,
            reminders: Vec::new(),
            next_reminder: None,
            rows: vec![],
            row_layout: Default::default(),
            selected: 0,
            selection: None,
            range_anchor: None,
            query: String::new(),
            filter: Filter::All,
            include_nested: true,
            expanded_tags: HashSet::new(),
            reveal_tag: None,
            tag_menu: Default::default(),
            note_menu: Default::default(),
            first_row: None,
            limit: PAGE_SIZE,
            more: false,
            draft: Draft::default(),
            draft_tags: String::new(),
            preset_snippet: None,
            disable_schedule: false,
            edit: None,
            detail_tags: String::new(),
            focus: true,
            scroll: false,
            previews: ui::Previews::default(),
            confirm: None,
            notice: None,
            errors: vec![],
            import: None,
            #[cfg(windows)]
            clip: None,
            #[cfg(windows)]
            clip_dirty: false,
            quick,
            quick_minutes,
            source_prefs,
            sources: Default::default(),
            article_images: None,
            article: None,
            finder: ui::Finder::default(),
            library_search: Default::default(),
            catalog: Catalog::default(),
            tag_rows: vec![],
            #[cfg(windows)]
            recognition: recognition::Recognition::default(),
            icons: ui::TagIcons::default(),
            thumbnails: ui::Thumbnails::default(),
            edit_tags: false,
            raw_view: false,
            collapsed: false,
            tray: false,
            hidden: false,
            #[cfg(windows)]
            hwnd,
            #[cfg(windows)]
            shell: None,
            #[cfg(windows)]
            cleartype: ui::cleartype::install(cc),
        };
        if let Err(err) = keys {
            app.warn_keys(format!(
                "Не удалось прочитать hotkeys.txt. Используются стандартные сочетания. {err:#}"
            ));
        }
        #[cfg(windows)]
        if hwnd != 0 {
            crate::desktop::init(hwnd);
            match crate::shell::start(
                cc.egui_ctx.clone(),
                ui::logo(),
                hwnd,
                app.location.clone(),
                app.hotkeys,
            ) {
                Ok(shell) => {
                    app.shell = Some(shell);
                    app.tray = true;
                }
                Err(err) => app.error(format!("Трей недоступен. {err}")),
            }
        }
        match library {
            Ok(icons) => app.icons.load(icons),
            Err(err) => app.error(format!("Не удалось загрузить значки. {err}")),
        }
        app.tasks.today();
        app.changed();
        app.restore_drafts();
        app
    }

    pub fn error(&mut self, msg: impl ToString) {
        let msg = msg.to_string();
        if !self.errors.contains(&msg) {
            self.errors.push(msg);
        }
    }

    pub(crate) fn say(&mut self, text: &str) {
        self.notice = Some((text.to_owned(), Instant::now() + Duration::from_secs(3)));
    }

    pub(crate) fn changed(&mut self) {
        self.undo = None;
        #[cfg(windows)]
        self.recognition.invalidate();
        self.reload_catalog();
        self.refresh();
    }

    pub(crate) fn reload_catalog(&mut self) {
        // The palette and link dialog capture a specific selection and
        // task/file slots. Never apply them to rows from another snapshot.
        self.commands = None;
        self.template_form = None;
        self.fragment = None;
        self.transform = None;
        self.link_dialog = None;
        self.review.dialog = None;
        self.sources = Default::default();
        self.article_images = None;
        self.library_search.invalidate();
        self.overview.reset();
        self.gallery.dirty = true;
        self.file_browser.dirty = true;
        self.finder.invalidate();
        let result = self.db.lock().unwrap().refresh_index(&mut self.index);
        match result {
            Ok((links, mut tasks, mut catalog)) => {
                self.index.agenda(&links, &mut tasks, &mut catalog);
                let plan = self.db.lock().unwrap().planner(&tasks);
                match plan {
                    Ok(view) => self.planner = view,
                    Err(err) => self.error(err),
                }
                let article_ids = self.db.lock().unwrap().articles();
                match article_ids {
                    Ok(ids) => self.articles = ids,
                    Err(err) => self.error(err),
                }
                self.links = Arc::new(links);
                self.tasks.replace_in(tasks, &self.planner);
                self.sync_tabs();
                self.next_reminder = self.tasks.next_time(None);
                if catalog.icons != self.catalog.icons {
                    self.icons.invalidate();
                }
                let catalog = catalog.with_snippets();
                self.tag_rows = ui::tag_rows(&catalog);
                self.catalog = catalog;
            }
            Err(err) => {
                self.links = Arc::default();
                self.error(format!("Не удалось обновить каталог. {err:#}"));
            }
        }
        #[cfg(windows)]
        self.schedule_reminder();
    }

    pub(crate) fn change_icon(&mut self, path: &str, change: ui::IconChange) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.moving() && !self.editing() && !self.edit_tags,
            "Завершите текущую операцию."
        );
        let mut db = self.db.lock().unwrap();
        match change {
            ui::IconChange::Assign(icon) => db.set_tag_icon(path, icon)?,
            ui::IconChange::Import { name, svg } => {
                let id = db.import_tag_icon(path, &name, &svg)?;
                self.icons
                    .insert(crate::store::CustomIcon { id, name, svg });
            }
            ui::IconChange::Remove(id) => {
                db.delete_custom_icon(id)?;
                self.icons.remove(id);
            }
        }
        drop(db);
        self.reload_catalog();
        Ok(())
    }

    pub fn refresh(&mut self) {
        if self.editing() {
            return;
        }
        let selected_id = self.rows.get(self.selected).map(|e| e.id);
        let result = self.db.lock().unwrap().notebook_page(
            &self.query,
            self.filter,
            self.limit + 1,
            self.include_nested,
            self.first_row,
        );
        match result {
            Ok(mut rows) => {
                self.more = rows.len() > self.limit;
                rows.truncate(self.limit);
                let index = rows.iter().position(|e| Some(e.id) == selected_id);
                if index.is_none() && matches!(self.page, Page::List | Page::Detail) {
                    self.navigate(Page::List);
                }
                // Results are newest first. After dropping several untagged notes,
                // stay on the next one even when earlier rows also disappeared.
                let next = if self.filter == Filter::Untagged {
                    // Pins break chronological order. Pick the next surviving neighbour.
                    let positions: std::collections::HashMap<_, _> =
                        rows.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
                    self.rows
                        .iter()
                        .skip(self.selected + 1)
                        .find_map(|e| positions.get(&e.id).copied())
                        .unwrap_or_else(|| self.selected.min(rows.len().saturating_sub(1)))
                } else {
                    0
                };
                let selected = index.unwrap_or(next);
                if let Some(row) = rows.get_mut(selected) {
                    let result = self.db.lock().unwrap().load_body(row);
                    if let Err(err) = result {
                        self.error(err);
                        return;
                    }
                }
                self.selected = selected;
                if let Some(checked) = self.selection.take().filter(|_| !rows.is_empty()) {
                    self.selection = Some(
                        rows.iter()
                            .map(|row| row.id)
                            .filter(|id| checked.contains(id))
                            .collect(),
                    );
                }
                self.range_anchor = self
                    .range_anchor
                    .filter(|id| rows.iter().any(|e| e.id == *id));
                self.row_layout = Default::default();
                self.rows = rows;
            }
            Err(e) => self.error(e),
        }
    }

    pub(crate) fn save_panel_widths(&mut self, widths: [f32; 2]) {
        if self.panel_widths != widths {
            self.panel_widths = widths;
            if let Err(err) = self.location.save_panel_widths(widths) {
                self.error(err);
            }
        }
    }

    pub(crate) fn open_files(&mut self) {
        if !self.editing() && !self.edit_tags && !self.moving() {
            self.end_selection();
            self.file_browser = ui::Files::default();
            if self.page == Page::Gallery {
                self.file_browser.archive = self.gallery.archive;
                self.file_browser.set_query(self.gallery.query.clone());
            }
            self.navigate(Page::Files);
        }
    }

    pub(crate) fn begin_rename_file(
        &mut self,
        id: i64,
        position: usize,
        file: &crate::store::Attachment,
    ) {
        if !self.editing() && !self.moving() && self.confirm.is_none() {
            self.confirm = Some(Confirm::RenameFile(ui::FileRename::new(id, position, file)));
        }
    }

    pub(crate) fn set_file_tags(
        &mut self,
        item: &crate::store::GalleryItem,
        raw: &str,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.moving() && !self.editing(),
            "Завершите текущую операцию"
        );
        let (_, change) = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.set_file_tags(item, raw))?;
        self.reload_catalog();
        self.undo = change.map(Undo::Library);
        self.say("Теги файла обновлены");
        Ok(())
    }

    pub(crate) fn rename_file(
        &mut self,
        rename: &ui::FileRename,
        name: &str,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.moving() && !self.editing(),
            "Завершите текущую операцию"
        );
        self.db
            .lock()
            .unwrap()
            .rename_file(rename.id, rename.position, &rename.path, name)?;
        self.changed();
        self.say("Файл переименован");
        Ok(())
    }

    pub(crate) fn open_gallery(&mut self) {
        if !self.editing() && !self.edit_tags && !self.moving() {
            self.end_selection();
            self.gallery = ui::Gallery::default();
            if self.page == Page::Files {
                self.gallery.query = self.file_browser.query.clone();
                self.gallery.archive = self.file_browser.archive;
            }
            self.navigate(Page::Gallery);
        }
    }

    pub(crate) fn refresh_gallery(&mut self) {
        if self.moving() || !self.gallery.dirty {
            return;
        }
        let result = self.db.lock().unwrap().gallery(
            &self.gallery.query,
            self.gallery.archive,
            self.gallery.limit + 1,
        );
        self.gallery.dirty = false;
        match result {
            Ok(mut items) => {
                self.gallery.more = items.len() > self.gallery.limit;
                items.truncate(self.gallery.limit);
                self.gallery.items = items.into();
            }
            Err(e) => {
                self.gallery.items = Default::default();
                self.gallery.more = false;
                self.error(e);
            }
        }
    }

    pub(crate) fn resize_image(&mut self, index: usize, width: Option<u8>) {
        let entry = self
            .edit
            .as_ref()
            .map_or_else(|| &self.rows[self.selected], |edit| &edit.original);
        let id = entry.id;
        let path = entry.files[index].path.clone();
        let result = self
            .db
            .lock()
            .unwrap()
            .set_image_width(id, index, &path, width);
        if let Err(e) = result {
            self.error(e);
            return;
        }
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            if let Some(file) = row.files.get_mut(index).filter(|file| file.path == path) {
                file.width_pct = width;
            }
        }
        if let Some(edit) = &mut self.edit {
            // Keep the editor's optimistic write baseline in sync. Staging a
            // file import also snapshots the metadata, so restart that copy.
            edit.original.files[index].width_pct = width;
            if self.live.pending() && edit.files_changed() {
                self.draft_changed();
            }
        }
    }

    pub fn select_filter(&mut self, filter: Filter) {
        if self.editing() {
            return;
        }
        self.query.clear();
        self.filter = filter;
        self.filter_changed();
    }

    /// The ordinary tag in this view, independent of its built-in type filter.
    pub(crate) fn shared_tag(&self) -> Option<&str> {
        let query = match self.page {
            Page::Tasks => return (!self.tasks.tag.is_empty()).then_some(self.tasks.tag.as_str()),
            Page::Files => &self.file_browser.query,
            Page::Gallery | Page::Search => return None,
            _ if self.filter.hidden() => return None,
            _ => &self.query,
        };
        query_tokens(query)
            .filter_map(|s| s.strip_prefix('#'))
            .find(|s| {
                !s.is_empty() && !stash::snippets::is_snippet(s) && !crate::store::tasks::builtin(s)
            })
    }

    pub(crate) fn open_notes(&mut self) {
        self.select_filter(Filter::All);
    }

    pub(crate) fn new_planner_task(&mut self) {
        if self.tasks.place().is_some() {
            self.tasks.create_here();
        } else {
            self.quick.open_planned_task(self.tasks.new_draft());
        }
    }

    pub(crate) fn go_place(&mut self, id: i64) {
        if self.editing()
            || self.edit_tags
            || self.tasks.editing()
            || self.moving()
            || self.planner.place(id).is_none()
        {
            return;
        }
        self.open_tasks();
        self.tasks.show_place(id);
    }

    pub(crate) fn return_to_planner(&mut self) {
        if self.editing() || self.edit_tags || self.tasks.editing() || self.moving() {
            return;
        }
        self.end_selection();
        if self
            .tasks
            .place()
            .is_some_and(|id| self.planner.place(id).is_none())
        {
            self.tasks.today();
        }
        self.navigate(Page::Tasks);
    }

    pub(crate) fn open_tasks(&mut self) {
        if self.editing() || self.edit_tags || self.tasks.editing() || self.moving() {
            return;
        }
        self.end_selection();
        // A scope change inside Tasks keeps an explicit Ctrl+click filter.
        // Entering from another section always starts with the entire list.
        if self.page != Page::Tasks {
            self.tasks.reset_filters();
        }
        self.navigate(Page::Tasks);
    }

    pub fn toggle_tag(&mut self, query: String) {
        if self.editing() || self.edit_tags {
            return;
        }
        let path = query.trim_start_matches('#');
        if crate::store::tasks::builtin(path) {
            if self.page == Page::Tasks {
                self.open_notes();
            } else {
                self.open_tasks();
            }
            return;
        }
        if stash::snippets::is_snippet(path) {
            let clear = matches!(self.page, Page::List | Page::Detail | Page::Compose)
                && self
                    .snippet_scope()
                    .is_some_and(|s| s.eq_ignore_ascii_case(path));
            self.query = if clear { String::new() } else { query };
            self.filter = if clear { Filter::All } else { Filter::Snippets };
        } else if self.page == Page::Tasks {
            self.tasks.toggle_tag(path);
            return;
        } else if self.page == Page::Files
            || self.snippet_scope().is_some() && self.page != Page::Gallery
        {
            let selected = self
                .shared_tag()
                .is_some_and(|tag| tag.to_lowercase() == path.to_lowercase());
            let current = if self.page == Page::Files {
                &self.file_browser.query
            } else {
                &self.query
            };
            let mut words: Vec<_> = query_tokens(current)
                .filter(|s| !s.starts_with('#') || stash::snippets::is_snippet(s))
                .collect();
            if !selected {
                words.push(&query);
            }
            let updated = words.join(" ");
            if self.page == Page::Files {
                self.file_browser.set_query(updated);
                self.focus = true;
                return;
            }
            self.query = updated;
        } else {
            if self.page != Page::Gallery
                && self.filter != Filter::Untagged
                && self.query.trim().to_lowercase() == query.to_lowercase()
            {
                self.query.clear();
            } else {
                self.query = query;
            }
            self.filter = Filter::All;
        }
        self.include_nested = true;
        self.filter_changed();
    }

    pub fn filtering_parent(&self) -> bool {
        self.filter != Filter::Untagged
            && query_tokens(&self.query)
                .filter_map(|token| token.strip_prefix('#'))
                .any(|path| {
                    !path.eq_ignore_ascii_case(stash::snippets::ROOT)
                        && self.catalog.is_parent(path)
                })
    }

    pub fn filter_changed(&mut self) {
        if self.editing() {
            return;
        }
        if self.filter == Filter::Notes
            && query_tokens(&self.query)
                .any(|word| word.starts_with('#') && stash::snippets::is_snippet(word))
        {
            self.filter = Filter::Snippets;
        }
        if !self.filtering_parent() {
            self.include_nested = true;
        }
        self.end_selection();
        // Reveal a selected subtag even when it was chosen outside the sidebar.
        for path in query_tokens(&self.query).filter_map(|token| token.strip_prefix('#')) {
            expand_ancestors(&mut self.expanded_tags, path);
        }
        self.navigate(Page::List);
        self.first_row = None;
        self.limit = PAGE_SIZE;
        self.refresh();
        self.choose_row(0);
        self.scroll = true;
    }

    pub fn load_more(&mut self) {
        if self.editing() {
            return;
        }
        self.limit += PAGE_SIZE;
        self.refresh();
    }

    pub(crate) fn snippet_scope(&self) -> Option<&str> {
        if !matches!(self.filter, Filter::All | Filter::Snippets) {
            return None;
        }
        query_tokens(&self.query)
            .filter_map(|s| s.strip_prefix('#'))
            .find(|s| stash::snippets::is_snippet(s))
            .or((self.filter == Filter::Snippets).then_some(stash::snippets::ROOT))
    }

    pub fn navigate(&mut self, page: Page) {
        // Only a fresh draft inherits the selected tags. Going
        // back without typing should not leave a new, invisible draft behind.
        if page == Page::Compose
            && matches!(self.page, Page::List | Page::Detail | Page::Tag)
            && !self.editing()
            && !self.has_draft()
        {
            let inherited: Vec<_> = self
                .snippet_scope()
                .into_iter()
                .chain(self.shared_tag())
                .collect();
            if !inherited.is_empty() {
                self.draft_tags = inherited.join(" ");
                self.preset_snippet = Some(self.draft_tags.clone());
            }
        }
        if page != Page::Compose {
            self.trail.clear();
            self.future.clear();
            self.destination = None;
        }
        self.show_page(page);
    }

    fn show_page(&mut self, page: Page) {
        self.sources.close();
        self.review.dialog = None;
        if self.filter != Filter::Untagged || !matches!(page, Page::List | Page::Detail) {
            self.review.enabled = false;
        }
        self.commands = None;
        self.transform = None;
        if self.editing() {
            return;
        }
        if page != Page::Compose
            && self.preset_snippet.take().as_ref() == Some(&self.draft_tags)
            && self.draft.body.is_empty()
            && self.draft.snippet_title.is_empty()
            && self.draft.files.is_empty()
            && !self.draft.starred
        {
            self.draft_tags.clear();
        }
        self.viewer = None;
        self.note_menu.take();
        if self.page == Page::Search && page != Page::Search {
            self.library_search.invalidate();
        }
        if self.page == Page::Files && page != Page::Files {
            self.file_browser = ui::Files::default();
        }
        if self.page == Page::Gallery && page != Page::Gallery {
            self.gallery = ui::Gallery::default();
        }
        self.confirm = None;
        self.previews.clear();
        self.edit_tags = false;
        self.raw_view = false;
        if page != self.page && (page == Page::Compose || self.page == Page::Compose) {
            self.live = Default::default();
        }
        if page == Page::Compose {
            self.queue_checkpoint();
            self.end_selection();
        }
        if page == Page::Tasks && self.page != Page::Tasks && !self.live.from_tasks {
            self.focus_mode = false;
        }
        if page == Page::Tasks && (self.filter != Filter::All || !self.query.is_empty()) {
            // The task list uses its own filters. Its reader uses the same
            // paged library as the feed, including for older source notes.
            self.query.clear();
            self.filter = Filter::All;
            self.include_nested = true;
            self.limit = PAGE_SIZE;
            self.first_row = None;
            self.refresh();
        }
        self.page = page;
        self.focus = true;
        self.scroll = true;
        if page == Page::Detail || self.reviewing() {
            self.focus = false;
        }
    }

    pub(crate) fn lock_editor_navigation(&self) -> bool {
        self.live.locked()
    }

    pub(crate) fn task_in_reader(&self) -> bool {
        self.page == Page::Tasks
            && self
                .rows
                .get(self.selected)
                .and_then(|row| self.primary_task(row))
                .is_some_and(|t| {
                    self.tasks.current_target()
                        == Some(stash::store::links::Target::Task(t.entry_id, t.marker))
                })
    }

    pub(crate) fn task_filter(&self) -> bool {
        self.page == Page::Tasks || self.live.from_tasks
    }

    pub fn editing(&self) -> bool {
        self.edit.is_some()
    }

    pub(crate) fn primary_task(&self, row: &Entry) -> Option<&crate::store::tasks::Task> {
        // The index is built from the full source. Standalone tasks have
        // no second note identity, even when a list preview is truncated.
        let task = self.tasks.first_for_entry(row.id)?;
        (row.syntax.is_none()
            && self
                .links
                .get(stash::store::links::Target::Note(row.id))
                .is_none())
        .then_some(task)
    }

    pub(crate) fn editor_tags(row: &Entry) -> String {
        let mut tags = row.manual_tags().to_vec();
        if row.syntax.is_none()
            && crate::store::tasks::primary(&row.body, &row.tags)
            && !tags.iter().any(|t| crate::store::tasks::builtin(t))
        {
            tags.push(crate::store::tasks::ROOT.to_owned());
        }
        tags.join(" ")
    }

    pub fn edit_selected(&mut self) {
        if self.page == Page::Compose
            || self.filter == Filter::Trash
            || self.settings.open
            || self.moving()
            || self.confirm.is_some()
        {
            return;
        }
        let Some(original) = self.rows.get(self.selected).cloned() else {
            return;
        };
        let inline = if original.files.is_empty() {
            Vec::new()
        } else {
            let bindings = self.db.lock().unwrap().article_images(original.id);
            match bindings {
                Ok(bindings) => bindings,
                Err(e) => {
                    self.error(e);
                    return;
                }
            }
        };
        let draft = Draft {
            inline,
            body: original.body.clone(),
            snippet_title: original.snippet_title.clone(),
            starred: original.starred,
            files: original
                .files
                .iter()
                .map(|f| Incoming::File(f.path.clone()))
                .collect(),
            ..Draft::default()
        };
        let tags = if self.edit_tags {
            self.detail_tags.clone()
        } else {
            Self::editor_tags(&original)
        };
        let from_tasks = self.page == Page::Tasks;
        self.show_page(Page::Compose);
        self.live.from_tasks = from_tasks;
        let slot = original.id;
        self.edit = Some(Edit {
            had_task_tag: original.syntax.is_none()
                && crate::store::tasks::primary(&original.body, &original.tags),
            original,
            draft,
            tags,
        });
        self.recover_text(slot);
    }

    pub fn active_draft(&mut self) -> &mut Draft {
        match &mut self.edit {
            Some(edit) => &mut edit.draft,
            None => &mut self.draft,
        }
    }

    fn finish_edit(&mut self, ctx: &Context) {
        if self.live.saved() {
            if let Some(e) = &self.edit {
                let section = entry_section(&e.original.body, &e.original.tags);
                let tags = e.original.tags.clone();
                self.follow_conversion(section, &tags);
            }
        }
        if self.live.from_new {
            self.disable_schedule = false;
        }
        let edited = self.edit.as_ref().map(|e| e.original.id);
        self.live = Default::default();
        if let Some(edit) = &self.edit {
            self.forget_draft(edit.original.id);
        }
        self.edit = None;
        for field in ["edit-body", "edit-tags", "edit-title"] {
            egui::text_edit::TextEditState::default().store(ctx, egui::Id::new(field));
        }
        self.errors
            .retain(|err| !err.starts_with("Изменения не сохранены."));
        self.show_page(Page::Detail);
        self.changed();
        if let Some(id) = edited {
            self.show_standalone(id);
        }
    }

    fn blocked_replacement(&self) -> bool {
        self.edit.as_ref().is_some_and(|edit| {
            edit.replaces_files() && self.draft.files.iter().chain(self.quick.files()).any(|input| {
                matches!(input, Incoming::File(path) if edit.original.files.iter().any(|f| f.path == *path))
            })
        })
    }

    fn save_edit(&mut self, ctx: &Context) {
        if self.blocked_replacement() {
            self.error("Изменения не сохранены. Вложение используется в другом черновике. Сначала сохраните черновик.");
            return;
        }
        let Some(edit) = &mut self.edit else {
            return;
        };
        edit.draft.tags = parse_tags(&edit.tags);
        let prepared = prepared_body(
            &edit.draft.body,
            &mut edit.draft.tags,
            Some((&edit.original, edit.had_task_tag)),
            self.live.from_new && !self.disable_schedule,
        );
        if edit.files_changed() && !edit.draft.files.is_empty() {
            let id = edit.original.id;
            self.import_draft(ctx, prepared, SaveTo::Edit(id));
            return;
        }
        let section = entry_section(&prepared, &edit.draft.tags);
        let original = std::mem::replace(&mut edit.draft.body, prepared);
        let result = self
            .db
            .lock()
            .unwrap()
            .update_checked(&edit.original, &edit.draft);
        edit.draft.body = original;
        self.saved_edit(ctx, section, result);
    }

    fn saved_edit(&mut self, ctx: &Context, section: Filter, result: anyhow::Result<()>) {
        match result {
            Ok(()) => {
                self.thumbnails.clear();
                if let Some(edit) = &self.edit {
                    let tags = edit.draft.tags.clone();
                    self.follow_conversion(section, &tags);
                }
                self.finish_edit(ctx);
                self.say("Изменения сохранены");
            }
            Err(err) => self.error(format!("Изменения не сохранены. {err:#}")),
        }
    }

    #[cfg(windows)]
    pub(crate) fn update_blocked(&self) -> bool {
        self.clip.is_some()
            || self.backups.running()
            || self.any_draft()
            || self.moving()
            || self.applying_keys
            || self.confirm.is_some()
    }

    #[cfg(windows)]
    pub(crate) fn launch_update(&mut self, ctx: &Context) {
        if self.update_blocked() {
            self.updates.error =
                Some("Перед запуском новой версии сохраните все черновики.".into());
            return;
        }
        if let crate::update::State::Ready(package) = &self.updates.state {
            match package.validate() {
                Ok(launch) => {
                    self.updates.launch = Some(launch);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                Err(err) => {
                    self.updates.error =
                        Some(format!("Проверка перед запуском не пройдена. {err:#}"))
                }
            }
        }
    }

    fn any_draft(&self) -> bool {
        self.edit_tags
            || self.tasks.editing()
            || self.has_draft()
            || self.quick.has_draft()
            || (!self.live.saved() && self.edit.as_ref().is_some_and(Edit::dirty))
    }

    pub fn has_draft(&self) -> bool {
        !self.draft.body.is_empty()
            || !self.draft.snippet_title.is_empty()
            || !self.draft.files.is_empty()
            || !self.draft_tags.is_empty()
            || self.draft.starred
    }

    pub(crate) fn toggle_note_pin(&mut self, index: usize) {
        if !crate::store::can_pin(&self.query, self.filter) || self.editing() || self.moving() {
            return;
        }
        let Some(note) = self.rows.get(index) else {
            return;
        };
        let id = note.id;
        let scope = crate::store::pin_scope(&self.query);
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.set_note_pin(id, scope, !note.pinned));
        match result {
            Ok(((), point)) => {
                self.finder.invalidate();
                self.undo = point.map(Undo::Library);
                let selected = self.selected == index;
                self.refresh();
                if selected {
                    self.select_by_id(id);
                }
            }
            Err(e) => self.error(e),
        }
    }

    pub(crate) fn reorder_note_pin(&mut self, id: i64, target: i64, after: bool) {
        let scope = crate::store::pin_scope(&self.query);
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.reorder_note_pin(id, target, scope, after));
        match result {
            Ok(((), point)) => {
                self.finder.invalidate();
                self.undo = point.map(Undo::Library);
                self.refresh();
            }
            Err(e) => self.error(e),
        }
    }

    pub(crate) fn reorder_tag_pin(&mut self, name: &str, target: &str, after: bool) {
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.reorder_tag_pin(name, target, after));
        match result {
            Ok(((), point)) => {
                self.reload_catalog();
                self.undo = point.map(Undo::Library);
            }
            Err(e) => self.error(e),
        }
    }

    pub(crate) fn toggle_tag_pin(&mut self, path: &str) {
        let pinned = self.catalog.pinned_tags.iter().any(|t| t == path);
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.set_tag_pin(path, !pinned));
        match result {
            Ok(((), point)) => {
                self.reload_catalog();
                self.undo = point.map(Undo::Library);
                if pinned {
                    expand_ancestors(&mut self.expanded_tags, path);
                }
                self.reveal_tag = Some(path.to_lowercase());
            }
            Err(e) => self.error(e),
        }
    }

    pub fn star(&mut self, index: usize) {
        if self.filter == Filter::Trash || self.editing() {
            return;
        }
        let Some(item) = self.rows.get(index) else {
            return;
        };
        let result = self.db.lock().unwrap().set_starred(item.id, !item.starred);
        match result {
            Ok(()) => {
                let (id, was, active) = (item.id, item.starred, !self.filter.hidden());
                self.star_changed(id, !was, active);
                self.undo = Some(Undo::Star(id, was, active));
            }
            Err(err) => self.error(err),
        }
    }

    // A star never changes the note text, links, tags, OCR or reminders.
    fn star_changed(&mut self, id: i64, value: bool, active: bool) {
        self.commands = None;
        self.transform = None;
        self.finder.invalidate();
        self.library_search.invalidate();
        self.overview.reset();
        if active {
            self.catalog.starred = if value {
                self.catalog.starred + 1
            } else {
                self.catalog.starred.saturating_sub(1)
            };
        }
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            row.starred = value;
        }
        if self.filter == Filter::Starred {
            self.refresh();
        }
    }

    pub(crate) fn end_selection(&mut self) {
        self.selection = None;
        self.range_anchor = None;
    }

    pub(crate) fn click_note(&mut self, index: usize, modifiers: Modifiers) {
        if self.editing() {
            return;
        }
        let additive = modifiers.ctrl || modifiers.command;
        if !modifiers.shift && !additive && self.selection.is_none() {
            if !self.choose_row(index) {
                return;
            }
            self.navigate(Page::Detail);
            if let Some(t) = self.current_target() {
                self.visit(t);
            }
            return;
        }
        if self.edit_tags {
            return;
        }
        if self.page == Page::Compose {
            self.navigate(Page::List);
        }
        let checked = self.selection.get_or_insert_with(HashSet::new);
        if modifiers.shift {
            // Use display order, including both endpoints, even in filtered lists.
            let start = self
                .range_anchor
                .and_then(|id| self.rows.iter().position(|row| row.id == id))
                .unwrap_or(self.selected);
            self.range_anchor = Some(self.rows[start].id);
            if !additive {
                checked.clear();
            }
            let range = start.min(index)..=start.max(index);
            checked.extend(self.rows[range].iter().map(|row| row.id));
        } else {
            let id = self.rows[index].id;
            self.range_anchor = Some(id);
            if !checked.insert(id) {
                checked.remove(&id);
                return;
            }
        }
        self.choose_row(index);
        self.previews.clear();
    }

    pub(crate) fn add_tag_to_entries(&mut self, ids: &[i64], path: &str) {
        if self.editing() || self.edit_tags || self.moving() || ids.is_empty() {
            return;
        }
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.add_tag_to_entries(ids, path));
        match result {
            Ok((0, _)) if ids.len() == 1 => self.say(&format!("У записи уже есть тег #{path}")),
            Ok((0, _)) => self.say(&format!("У всех выбранных записей уже есть тег #{path}")),
            Ok((count, point)) => {
                if self.reviewing() {
                    self.end_selection();
                }
                self.review.remember(&[path.to_owned()]);
                if crate::store::tasks::builtin(path) || stash::snippets::is_snippet(path) {
                    let section = if crate::store::tasks::builtin(path) {
                        Filter::All
                    } else {
                        Filter::Snippets
                    };
                    let mut tags = vec![path.to_owned()];
                    if let Some(tag) = self.shared_tag() {
                        tags.push(tag.to_owned());
                    }
                    self.follow_conversion(section, &tags);
                }
                self.changed();
                self.undo = point.map(|p| Undo::Triage(p, ids[0]));
                if ids.len() == 1 {
                    self.say(&format!("Добавлен тег #{path}"));
                } else {
                    self.say(&format!(
                        "Добавлен тег #{path} · Обновлено {count} из {}",
                        ids.len()
                    ));
                }
            }
            Err(err) => self.error(format!("Не удалось добавить тег. {err:#}")),
        }
    }

    #[cfg(windows)]
    fn schedule_reminder(&self) {
        if let Some(shell) = &self.shell {
            // Recheck local wall time after sleep and time zone changes.
            let delay = self.next_reminder.map_or(0, |time| {
                (time - chrono::Local::now().naive_local())
                    .num_milliseconds()
                    .clamp(1, 60_000) as u32
            });
            let delay = match self.catalog.next_purge {
                None => delay,
                Some(t) => {
                    let until = t
                        .saturating_sub(chrono::Utc::now().timestamp())
                        .saturating_mul(1000)
                        .clamp(1, 60_000) as u32;
                    if delay == 0 {
                        until
                    } else {
                        delay.min(until)
                    }
                }
            };
            shell.schedule(delay);
        }
    }

    fn poll_reminders(&mut self, ctx: &Context, now: chrono::NaiveDateTime) {
        let Some(next) = self.next_reminder else {
            return;
        };
        if next > now {
            #[cfg(windows)]
            if self.shell.is_some() {
                return;
            }
            let ms = (next - now).num_milliseconds().clamp(1, 60_000);
            ctx.request_repaint_after(Duration::from_millis(ms as u64));
            return;
        }
        let result = self.db.lock().unwrap().take_due_reminders(now);
        match result {
            Ok(messages) => {
                self.next_reminder = self.tasks.next_time(Some(now));
                if !messages.is_empty() {
                    #[cfg(windows)]
                    if let Some(shell) = &self.shell {
                        shell.notify(&messages.join("\n"), true);
                    }
                    self.reminders.extend(messages);
                }
            }
            Err(err) => {
                self.error(format!("Не удалось проверить напоминания. {err:#}"));
                self.next_reminder = Some(now + chrono::TimeDelta::minutes(1));
            }
        }
        #[cfg(windows)]
        self.schedule_reminder();
        ctx.request_repaint();
    }

    pub(crate) fn remember_change(&mut self, point: Option<crate::store::Change>) {
        self.changed();
        self.undo = point.map(Undo::Library);
    }

    pub(crate) fn toggle_task(&mut self, task: &crate::store::tasks::Task) {
        if self.editing() || self.edit_tags || self.moving() || self.tasks.editing() {
            return;
        }
        let today = chrono::Local::now().date_naive();
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.set_task_done_on(task, !task.done, today));
        match result {
            Ok((next, point)) => {
                self.changed();
                self.undo = point.map(Undo::Library);
                if let Some(date) = next {
                    let time = task
                        .time
                        .map_or_else(String::new, |t| format!(" в {}", t.format("%H:%M")));
                    self.say(&format!(
                        "Выполнено · Следующий срок {}{time}",
                        date.format("%d.%m.%Y")
                    ));
                }
            }
            Err(err) => self.error(format!("Не удалось изменить задачу. {err:#}")),
        }
    }

    pub(crate) fn save_task(
        &mut self,
        original: Option<&crate::store::tasks::Task>,
        draft: &crate::store::tasks::TaskDraft,
    ) -> anyhow::Result<i64> {
        anyhow::ensure!(
            !self.editing() && !self.edit_tags && !self.moving(),
            "Завершите текущую операцию."
        );
        let (id, point) = {
            let mut db = self.db.lock().unwrap();
            match original {
                Some(task) => {
                    let (_, point) = db.reversible(|db| db.edit_task(task, draft))?;
                    (task.entry_id, point)
                }
                None => (db.create_task(draft)?, None),
            }
        };
        self.changed();
        self.undo = point.map(Undo::Library);
        Ok(id)
    }

    pub(crate) fn task_sources(&self, task_id: i64) -> Vec<(i64, String)> {
        self.links
            .task_parents(task_id)
            .iter()
            .filter_map(|&id| {
                self.links
                    .get(stash::store::links::Target::Note(id))
                    .map(|n| (id, n.title.clone()))
            })
            .collect()
    }

    pub(crate) fn open_task_source(&mut self, task_id: i64, note_id: i64) {
        self.open_target(stash::store::links::Target::Note(note_id));
        self.jump_task = Some((note_id, task_id));
    }

    pub(crate) fn open_task_note(&mut self, entry_id: i64) {
        self.open_parent_note(entry_id, false);
    }

    pub(crate) fn open_parent_note(&mut self, entry_id: i64, archive: bool) {
        self.select_filter(if archive {
            Filter::Archive
        } else {
            Filter::All
        });
        if !archive && self.show_standalone(entry_id) {
            return;
        }
        if self.select_by_id(entry_id) {
            self.navigate(Page::Detail);
        } else {
            self.error("Исходная заметка больше не найдена");
        }
    }

    // Never let an abbreviated list body reach the reader, clipboard or editor.
    fn choose_row(&mut self, index: usize) -> bool {
        let Some(row) = self.rows.get_mut(index) else {
            return false;
        };
        if !row.has_full_body() {
            let loaded = self.db.lock().unwrap().load_body(row);
            if let Err(err) = loaded {
                self.error(err);
                return false;
            }
        }
        if self.selected != index {
            if let Some(previous) = self.rows.get_mut(self.selected) {
                previous.compact_body();
            }
            self.selected = index;
        }
        true
    }

    fn newer_rows(&self, id: i64, count: usize) -> anyhow::Result<Vec<i64>> {
        self.db.lock().unwrap().previous_notes(
            &self.query,
            self.filter,
            self.include_nested,
            id,
            count,
        )
    }

    pub(crate) fn load_newer(&mut self) {
        let Some(id) = self.first_row else {
            return;
        };
        if self.editing() {
            return;
        }
        match self.newer_rows(id, PAGE_SIZE + 1) {
            Ok(ids) => {
                self.first_row = (ids.len() > PAGE_SIZE).then(|| ids[PAGE_SIZE - 1]);
                self.limit += ids.len().min(PAGE_SIZE);
                self.refresh();
                self.scroll = true;
            }
            Err(err) => self.error(err),
        }
    }

    fn select_by_id(&mut self, entry_id: i64) -> bool {
        if (self.more || self.first_row.is_some()) && !self.rows.iter().any(|e| e.id == entry_id) {
            let before = PAGE_SIZE / 3;
            match self.newer_rows(entry_id, before + 1) {
                Ok(ids) => self.first_row = (ids.len() > before).then(|| ids[before - 1]),
                Err(err) => {
                    self.error(err);
                    return false;
                }
            }
            self.limit = PAGE_SIZE;
            self.refresh();
        }
        if let Some(index) = self.rows.iter().position(|row| row.id == entry_id) {
            self.scroll = true;
            self.choose_row(index)
        } else {
            false
        }
    }

    // Follow the edited entry when a change adds or removes its reserved
    // snippet tag. Otherwise keep the active searches and shelf untouched.
    fn follow_conversion(&mut self, section: Filter, tags: &[String]) {
        if let Some(scope) = self.snippet_scope() {
            let scope = scope.to_lowercase();
            if section != Filter::Snippets
                || (scope != stash::snippets::ROOT
                    && !tags.iter().any(|t| {
                        t.to_lowercase() == scope
                            || self.include_nested
                                && t.to_lowercase().starts_with(&format!("{scope}/"))
                    }))
            {
                self.new_entry_scope(section, tags);
                self.end_selection();
            }
        } else if matches!(self.filter, Filter::Notes | Filter::Snippets) && self.filter != section
        {
            self.new_entry_scope(section, tags);
            self.end_selection();
        }
    }

    pub(crate) fn convert_entry(&mut self, id: i64, kind: crate::store::EntryKind) {
        if self.editing() || self.edit_tags || self.moving() || self.filter.hidden() {
            return;
        }
        let selected = self.rows.get(self.selected).is_some_and(|row| row.id == id)
            || self.page == Page::Tasks;
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.convert_entry(id, kind));
        match result {
            Ok(((), point)) => {
                if selected {
                    self.end_selection();
                    self.raw_view = false;
                    if self.page == Page::Tasks {
                        self.navigate(Page::Detail);
                    }
                }
                self.changed();
                // A converted item may no longer match #snippets or the
                // previous search. Follow it only if it was the open entry.
                if selected {
                    self.reveal_created(id);
                }
                self.undo = point.map(|p| Undo::Triage(p, id));
                self.say("Тип записи изменён · Ctrl+Z для отмены");
            }
            Err(err) => self.error(format!("Не удалось изменить тип записи. {err:#}")),
        }
    }

    pub fn update_tags(&mut self) {
        if self.editing() {
            return;
        }
        let Some(id) = self.rows.get(self.selected).map(|item| item.id) else {
            return;
        };
        let tags = parse_tags(&self.detail_tags);
        let section = entry_section(&self.rows[self.selected].body, &tags);
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.set_editor_tags(id, &tags));
        match result {
            Ok(((), point)) => {
                self.edit_tags = false;
                self.follow_conversion(section, &tags);
                if self.page == Page::Tasks && !tags.iter().any(|t| crate::store::tasks::builtin(t))
                {
                    self.navigate(Page::Detail);
                }
                self.review.remember(&tags);
                self.changed();
                self.show_standalone(id);
                self.undo = point.map(|p| Undo::Triage(p, id));
                self.say("Теги обновлены");
            }
            Err(err) => self.error(err),
        }
    }

    fn reset_draft(&mut self, ctx: &Context) {
        self.live = Default::default();
        self.forget_draft(0);
        for field in ["draft", "draft_tags", "draft_title"] {
            // A new draft must never undo into the previous one.
            egui::text_edit::TextEditState::default().store(ctx, egui::Id::new(field));
        }
        self.errors
            .retain(|error| !error.starts_with("Запись не сохранена."));
        self.draft = Draft::default();
        self.draft_tags.clear();
        self.preset_snippet = None;
        self.disable_schedule = false;
        self.previews.clear();
    }

    pub fn save(&mut self, ctx: &Context) {
        if self.moving() {
            return;
        }
        self.live.stop();
        if self.editing() && self.live.saved() {
            self.finish_edit(ctx);
            return;
        }
        if self.editing() {
            self.save_edit(ctx);
            return;
        }
        self.draft.tags = parse_tags(&self.draft_tags);
        let prepared = prepared_body(
            &self.draft.body,
            &mut self.draft.tags,
            None,
            !self.disable_schedule,
        );
        if !self.draft.files.is_empty() {
            self.import_draft(ctx, prepared, SaveTo::New);
            return;
        }
        let original = std::mem::replace(&mut self.draft.body, prepared);
        let section = entry_section(&self.draft.body, &self.draft.tags);
        let result = self.db.lock().unwrap().insert(&self.draft);
        self.draft.body = original;
        self.saved_note(ctx, section, result);
    }

    // Keep only the selected tags that still match the new entry. Search
    // words and source filters can otherwise hide a successful autosave.
    fn new_entry_scope(&mut self, section: Filter, tags: &[String]) {
        let matches = |tag: &&str| {
            let key = tag.to_lowercase();
            tags.iter().any(|s| {
                s.to_lowercase() == key
                    || (self.include_nested || key == stash::snippets::ROOT)
                        && s.to_lowercase().starts_with(&format!("{key}/"))
            })
        };
        let snippet = self
            .snippet_scope()
            .filter(|_| section == Filter::Snippets)
            .filter(matches);
        let shared = self.shared_tag().filter(matches);
        let query = snippet
            .into_iter()
            .chain(shared)
            .map(|s| format!("#{s}"))
            .collect::<Vec<_>>()
            .join(" ");
        self.reveal_tag = snippet.map(str::to_lowercase);
        if self.reveal_tag.is_none() {
            self.filter = Filter::All;
        }
        self.query = query;
        self.first_row = None;
        self.limit = PAGE_SIZE;
    }

    fn show_standalone(&mut self, id: i64) -> bool {
        if let Some(marker) = self
            .tasks
            .first_for_entry(id)
            .map(|t| t.marker)
            .filter(|_| {
                self.links
                    .get(stash::store::links::Target::Note(id))
                    .is_none()
            })
        {
            self.navigate(Page::Tasks);
            self.tasks.show_target(id, marker);
            return true;
        }
        false
    }

    fn reveal_created(&mut self, id: i64) {
        if self.page != Page::Compose && self.show_standalone(id) {
            return;
        }
        if !self.select_by_id(id) && (!self.query.is_empty() || self.filter != Filter::All) {
            self.filter = Filter::All;
            self.query.clear();
            self.include_nested = true;
            self.first_row = None;
            self.refresh();
            self.select_by_id(id);
        }
    }

    fn saved_note(&mut self, ctx: &Context, section: Filter, result: anyhow::Result<i64>) {
        match result {
            Ok(id) => {
                let tags = std::mem::take(&mut self.draft.tags);
                self.new_entry_scope(section, &tags);
                self.reset_draft(ctx);
                self.navigate(Page::List);
                self.changed();
                self.reveal_created(id);
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("query")));
                self.say("Запись сохранена");
            }
            Err(err) => self.error(format!("Запись не сохранена. {err:#}")),
        }
    }

    fn open_result(&mut self, ctx: &Context, query: String, id: i64) {
        self.query = query;
        self.filter = Filter::All;
        self.include_nested = true;
        self.filter_changed();
        if self.show_standalone(id) || self.select_by_id(id) {
            if self.page != Page::Tasks {
                self.navigate(Page::Detail);
            }
            if let Some(t) = self.current_target() {
                self.visit(t);
            }
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("query")));
        } else {
            self.error("Запись больше не найдена");
        }
        #[cfg(windows)]
        self.show(ctx, self.page);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    pub fn copy_selected(&mut self, ctx: &Context) {
        let Some(entry) = self.rows.get(self.selected) else {
            return;
        };
        match copy_entry(ctx, entry) {
            Ok(msg) => self.say(msg),
            Err(err) => self.error(err),
        }
    }

    pub fn attach(&mut self, files: Vec<Incoming>) {
        if !files.is_empty() {
            if self.page != Page::Compose {
                self.navigate(Page::Compose);
            }
            self.active_draft().files.extend(files);
            self.draft_changed();
        }
    }

    fn hide(&mut self, ctx: &Context) {
        self.hidden = true;
        self.autosave(ctx, Instant::now());
        self.poll_live(ctx, Instant::now());
        // A settings preview may have been dismissed by the close button.
        self.theme.apply(ctx);
        let _ = ui::fonts::apply(ctx, &self.fonts);
        self.notice = None;
        self.tag_menu.take();
        self.note_menu.take();
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    pub fn back(&mut self, ctx: &Context) {
        if let Some(edit) = &self.edit {
            if !self.live.saved() && edit.dirty() {
                self.confirm = Some(Confirm::DiscardEdit);
            } else {
                self.finish_edit(ctx);
            }
        } else if self.edit_tags {
            self.edit_tags = false;
        } else if self.selection.is_some() {
            self.end_selection();
        } else if self.page == Page::Search && self.library_search.dismiss_panel() {
            self.focus = true;
        } else if self.page == Page::Tag {
            self.select_filter(Filter::All);
        } else if self.page == Page::Files && self.file_browser.preview.is_some() {
            if !self
                .file_browser
                .preview
                .as_mut()
                .is_some_and(|p| p.dismiss_controls(ctx))
            {
                self.file_browser.preview = None;
            }
            ctx.request_repaint();
        } else if !self.trail.is_empty() && self.page != Page::Compose {
            self.previous_link();
        } else if self.page != Page::List {
            self.navigate(Page::List);
            self.refresh();
        } else if self.tray {
            self.hide(ctx);
        }
    }

    fn apply_tag_change(&mut self, plan: TagMove, message: &str) {
        if self.editing() || self.edit_tags || self.moving() {
            return;
        }
        let result = self
            .db
            .lock()
            .unwrap()
            .reversible(|db| db.apply_tag_change(&plan));
        match result {
            Ok((count, point)) => {
                // Keep unrelated filters, the selected record and draft fields intact.
                self.reload_catalog();
                self.query = remap_query(&self.query, &plan, &self.catalog);
                self.gallery.query = remap_query(&self.gallery.query, &plan, &self.catalog);
                self.trail.clear();
                self.future.clear();
                self.destination = None;
                if self.page == Page::Tag && self.query.is_empty() {
                    self.navigate(Page::List);
                }
                self.file_browser.set_query(remap_query(
                    &self.file_browser.query,
                    &plan,
                    &self.catalog,
                ));
                if !self.tasks.tag.is_empty() {
                    let tag = remap_query(&format!("#{}", self.tasks.tag), &plan, &self.catalog);
                    self.tasks.tag = tag.trim_start_matches('#').to_owned();
                }
                self.expanded_tags = self
                    .expanded_tags
                    .drain()
                    .map(|path| {
                        plan.remap(&path)
                            .map(|new| new.to_lowercase())
                            .unwrap_or(path)
                    })
                    .filter(|path| !path.is_empty())
                    .collect();
                expand_ancestors(&mut self.expanded_tags, plan.to());
                self.reveal_tag = (!plan.to().is_empty()).then(|| plan.to().to_lowercase());
                self.expanded_tags
                    .retain(|path| self.catalog.is_parent(path));
                if !self.filtering_parent() {
                    self.include_nested = true;
                }
                self.refresh();
                self.undo = point.map(Undo::Library);
                self.say(&format!("{message}. Обновлено записей и файлов — {count}"));
            }
            Err(err) => self.error(format!("Не удалось изменить тег. {err:#}")),
        }
    }

    pub fn confirm_action(&mut self, ctx: &Context, action: Confirm) {
        self.confirm = None;
        match action {
            Confirm::MoveOrMergeTag(plan) => {
                let message = if plan.is_merge() {
                    "Теги объединены"
                } else {
                    "Тег перенесён"
                };
                self.apply_tag_change(plan, message);
            }
            Confirm::RenameTag { source, name, .. } => {
                match self.catalog.tag_rename(&source, &name) {
                    Ok(plan) if plan.is_merge() => {
                        // Submitting a name is not consent to combine two branches.
                        self.confirm = Some(Confirm::MoveOrMergeTag(plan));
                        ctx.request_repaint();
                    }
                    Ok(plan) => self.apply_tag_change(plan, "Тег переименован"),
                    Err(err) => self.error(err),
                }
            }
            Confirm::Icon(_) | Confirm::RenameFile(_) | Confirm::FileTags(_) => {} // Handled by the dialog.
            Confirm::DeleteTag(plan) => self.apply_tag_change(plan, "Тег удалён"),
            Confirm::Delete(ids, permanent) => {
                let action = if permanent {
                    ShelfAction::Purge
                } else {
                    ShelfAction::Trash
                };
                self.apply_shelf(&ids, action);
            }
            Confirm::Clear => self.reset_draft(ctx),
            Confirm::DiscardEdit => self.finish_edit(ctx),
            Confirm::Quit => {
                if let Some(edit) = &self.edit {
                    self.forget_draft(edit.original.id);
                }
                self.edit = None;
                self.tray = false;
                self.reset_draft(ctx);
                self.quick = ui::Quick::default();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    #[cfg(windows)]
    fn show(&mut self, ctx: &Context, page: Page) {
        self.hidden = false;
        self.settings = ui::Settings::default();
        self.navigate(page);
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        crate::shell::activate(self.hwnd);
    }

    #[cfg(windows)]
    fn shell_events(&mut self, ctx: &Context) {
        use crate::shell::Action;
        self.poll_clip();
        if self.clip.is_some() {
            return;
        }
        while let Some(action) = self.shell.as_ref().and_then(|s| s.rx.try_recv().ok()) {
            match action {
                Action::Compose => {
                    self.finder.dismiss(ctx);
                    self.quick.open();
                }
                Action::Task => {
                    self.finder.dismiss(ctx);
                    self.quick.open_task();
                }
                Action::Search => {
                    self.quick.dismiss(ctx);
                    self.finder.open();
                }
                Action::ReminderTick => self.schedule_reminder(),
                Action::NotificationClick => {
                    self.finder.dismiss(ctx);
                    self.quick.dismiss(ctx);
                    if self.tasks.editing()
                        || self.editing()
                        || self.edit_tags
                        || self.confirm.is_some()
                    {
                        self.show(ctx, self.page);
                    } else {
                        self.end_selection();
                        self.tasks.reset_filters();
                        self.show(ctx, Page::Tasks);
                    }
                }
                Action::Library => {
                    self.finder.dismiss(ctx);
                    self.quick.dismiss(ctx);
                    if self.tasks.editing() {
                        self.show(ctx, self.page);
                    } else {
                        self.show(ctx, Page::List);
                        self.select_filter(Filter::All);
                    }
                }
                Action::Capture {
                    data: Ok((draft, _)),
                    paths,
                } if !draft.files.is_empty() => {
                    self.start_import(
                        ctx,
                        SaveTo::New,
                        imports::Source::Capture,
                        draft,
                        paths && self.source_prefs.files,
                    );
                    if self.importing() {
                        return;
                    }
                }
                Action::Capture { data, .. } => {
                    let result = data.and_then(|(draft, mut source)| {
                        // A tray event can wait behind a save or a settings change.
                        if !self.source_prefs.window {
                            source.app.clear();
                            source.title.clear();
                        }
                        if !self.source_prefs.url {
                            source.url.clear();
                        }
                        self.db
                            .lock()
                            .unwrap()
                            .insert_captured(&draft, &source)
                            .map_err(|_| {
                                "Не удалось сохранить запись. Проверьте место на диске.".to_owned()
                            })
                    });
                    self.capture_result(result);
                }
                Action::Clip(request) => {
                    self.import_clip(ctx, *request);
                    if self.clip.is_some() {
                        return;
                    }
                }
                Action::Registered(active) => self.registered(active),
                Action::Rebound(result) => self.finish_rebind(result),
                Action::Warning(message) => self.error(message),
                Action::Unavailable(message) => {
                    self.tray = false;
                    self.show(ctx, self.page);
                    self.error(message);
                }
                Action::Available => self.tray = true,
                Action::Quit => {
                    self.finder.dismiss(ctx);
                    self.quick.dismiss(ctx);
                    if self.any_draft() {
                        self.show(ctx, self.page);
                        self.confirm = Some(Confirm::Quit);
                    } else {
                        self.confirm_action(ctx, Confirm::Quit);
                    }
                }
            }
        }
        if let Some(result) = crate::desktop::take_paste() {
            if self.modal_open() {
                return;
            }
            if self.accepts_typing(ctx) {
                self.append_at_end(ctx);
            }
            match result {
                Ok(files) => self.receive_files(ctx, files),
                Err(err) => self.error(err),
            }
        }
    }

    pub fn storage_path(&self) -> &Path {
        &self.root
    }

    fn warn_keys(&mut self, message: String) {
        self.error(&message);
        self.key_warnings.push(message);
    }

    #[cfg(any(windows, test))]
    fn registered(&mut self, active: Bindings) {
        self.active_keys = active;
        let unavailable = self
            .hotkeys
            .enabled()
            .filter(|&(cmd, chord)| active.get(cmd) != Some(chord))
            .map(|(cmd, chord)| format!("{} ({chord})", cmd.label()))
            .collect::<Vec<_>>();
        if !unavailable.is_empty() {
            self.warn_keys(format!(
                "Не удалось включить {}. Проверьте раздел «Клавиши» в настройках.",
                unavailable.join(", ")
            ));
        }
    }

    pub fn apply_hotkeys(&mut self) {
        if self.applying_keys {
            return;
        }
        let next = self.settings.keys;
        if let Err(err) = next.validate() {
            self.settings.error = Some(err.to_string());
            return;
        }
        #[cfg(windows)]
        if let Some(shell) = &self.shell {
            match shell.rebind(next) {
                Ok(()) => {
                    self.settings.error = None;
                    self.applying_keys = true;
                }
                Err(err) => {
                    self.settings.error = Some(format!("Не удалось отправить настройки. {err}"))
                }
            }
            return;
        }
        self.settings.error = Some("Глобальные клавиши требуют запущенного трея Windows.".into());
    }

    #[cfg(any(windows, test))]
    fn finish_rebind(&mut self, result: Result<Bindings, String>) {
        self.applying_keys = false;
        match result {
            Ok(keys) => {
                self.hotkeys = keys;
                self.active_keys = keys;
                for warning in self.key_warnings.drain(..) {
                    self.errors.retain(|message| message != &warning);
                }
                self.settings = ui::Settings::default();
                self.say("Горячие клавиши сохранены");
            }
            Err(err) if self.settings.open => self.settings.error = Some(err),
            Err(err) => self.error(err),
        }
    }

    pub fn open_settings(&mut self) {
        if self.applying_keys || self.editing() || self.moving() {
            return;
        }
        self.backups.edited = self.backups.policy;
        self.settings = ui::Settings {
            open: true,
            keys: self.hotkeys,
            compact_list: self.compact_list,
            counters: self.counters,
            quick_minutes: self.quick_minutes,
            source_prefs: self.source_prefs,
            fonts: self.fonts.clone(),
            ..Default::default()
        };
        self.focus = false;
    }

    pub(crate) fn save_source_prefs(&mut self) -> bool {
        let prefs = self.settings.source_prefs;
        if let Err(err) = self.location.save_source_prefs(prefs) {
            self.settings.error = Some(format!("Настройки источников не сохранены. {err:#}"));
            return false;
        }
        self.source_prefs = prefs;
        self.quick.record_paths = prefs.files;
        true
    }

    pub fn save_quick_minutes(&mut self) -> bool {
        let minutes = self.settings.quick_minutes;
        if let Err(err) = self.location.save_quick_minutes(minutes) {
            self.settings.error = Some(format!("Настройка не сохранена. {err:#}"));
            return false;
        }
        self.quick_minutes = minutes;
        self.quick.set_remember_minutes(minutes);
        true
    }

    pub fn save_fonts(&mut self, ctx: &Context) -> bool {
        let draft = &self.settings.fonts;
        let result = ui::fonts::apply(ctx, draft).and_then(|_| self.location.save_fonts(draft));
        if let Err(err) = result {
            self.settings.error = Some(format!("Шрифты не сохранены. {err:#}"));
            return false;
        }
        self.fonts = draft.clone();
        true
    }

    pub(crate) fn save_counters(&mut self) -> bool {
        let counters = self.settings.counters;
        if self.counters != counters {
            if let Err(err) = self.location.save_sidebar_counters(counters) {
                self.settings.error = Some(format!("Настройки счётчиков не сохранены. {err:#}"));
                return false;
            }
            self.counters = counters;
        }
        true
    }

    pub(crate) fn set_density(&mut self, compact: bool) -> bool {
        if self.compact_list != compact {
            if let Err(e) = self.location.save_compact_list(compact) {
                self.error(e);
                return false;
            }
            self.compact_list = compact;
        }
        true
    }

    pub(crate) fn toggle_top(&mut self, ctx: &Context) {
        self.on_top = !self.on_top;
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if self.on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }));
        self.say(if self.on_top {
            "Окно поверх остальных"
        } else {
            "Обычное расположение окна"
        });
    }

    pub(crate) fn toggle_focus(&mut self) {
        self.focus_mode = !self.focus_mode;
        if self.focus_mode {
            self.end_selection();
            self.focus = false;
        }
    }

    pub fn save_theme(&mut self) -> bool {
        let Some(choice) = self.settings.preview else {
            return true;
        };
        if let Err(err) = self.location.save_theme(choice.id) {
            self.settings.error = Some(format!("Тема не сохранена. {err:#}"));
            return false;
        }
        self.theme = choice;
        true
    }

    pub fn moving(&self) -> bool {
        self.importing()
            || self.move_job.is_some()
            || self.settings.export.running()
            || self.backups.restoring()
    }

    pub fn start_move(&mut self) {
        #[cfg(windows)]
        if self.clip.is_some() {
            self.settings.error = Some("Дождитесь сохранения статьи.".into());
            return;
        }
        if self.moving() || self.editing() {
            return;
        }
        if self.edit_tags {
            self.settings.error = Some("Завершите редактирование тегов перед переносом.".into());
            return;
        }
        if self.backups.running() {
            self.settings.error = Some("Дождитесь окончания операции с хранилищем.".into());
            return;
        }
        let Some(target) = self.settings.destination.take() else {
            return;
        };
        if let Some(writer) = &mut self.writer {
            if let Err(err) = writer.reserve(&target) {
                self.settings.error = Some(format!("Папка недоступна. {err:#}"));
                return;
            }
        }
        self.library_search.invalidate();
        let db = self.db.clone();
        let location = self.location.clone();
        self.settings.error = None;
        match thread::Builder::new()
            .name("stash-move".into())
            .spawn(move || db.lock().unwrap().move_to(&location, &target))
        {
            Ok(job) => self.move_job = Some(job),
            Err(err) => {
                if let Some(writer) = &mut self.writer {
                    writer.finish_move(false);
                }
                self.settings.error = Some(format!("Не удалось начать перенос. {err}"));
            }
        }
    }

    fn poll_move(&mut self) {
        if !self.move_job.as_ref().is_some_and(JoinHandle::is_finished) {
            return;
        }
        let job = self.move_job.take().unwrap();
        let result = job.join().unwrap_or_else(|_| {
            // A worker panic must not take the editor and its unsaved drafts with it.
            self.db.clear_poison();
            if self.db.lock().unwrap().root() == self.root {
                Err(anyhow::anyhow!("Не удалось завершить перенос."))
            } else {
                Ok(Some(
                    "Путь изменён. Проверьте оставшиеся файлы в прежней папке.".to_owned(),
                ))
            }
        });
        if let Some(writer) = &mut self.writer {
            writer.finish_move(result.is_ok());
        }
        match result {
            Err(err) => {
                self.settings.error = Some(format!("Данные остались в прежней папке. {err:#}"))
            }
            Ok(warning) => {
                let new_root = self.db.lock().unwrap().root().to_owned();
                // A file pasted from our own library may still be in a draft.
                self.draft.rebase_files(&self.root, &new_root);
                self.quick.rebase_files(&self.root, &new_root);
                self.root = new_root;
                self.backups.report = None;
                self.settings = ui::Settings::default();
                self.previews.clear();
                self.thumbnails.clear();
                self.reader_images.clear();
                self.changed();
                self.say("Хранилище перенесено");
                if let Some(warning) = warning {
                    self.error(warning);
                }
            }
        }
    }

    pub(crate) fn modal_open(&self) -> bool {
        self.importing()
            || self.article.is_some()
            || self.sources.open()
            || self.review.dialog.is_some()
            || self.viewer.is_some()
            || self.commands.is_some()
            || self.transform.is_some()
            || self.task_insert.is_some()
            || self.fragment.is_some()
            || self.history.is_some()
            || self.template_form.is_some()
            || self.file_browser.dialog.is_some()
            || self.link_dialog.is_some()
            || self.confirm.is_some()
            || self.settings.open
            || self.tasks.editing()
    }

    fn keyboard(&mut self, ctx: &Context) {
        if ui::TaskView::properties_open(ctx)
            || ui::planner::dialog_open(ctx)
            || self.task_insert.is_some()
            || self.file_browser.dialog.is_some()
            || self.article.is_some()
            || self.sources.open()
            || self.review.dialog.is_some()
            || self.viewer.is_some()
            || self.history.is_some()
            || self.template_form.is_some()
            || self.link_dialog.is_some()
            || self.settings.open
            || self.tag_menu.is_some()
            || self.note_menu.is_some()
            || (self.tasks.editing() && self.confirm.is_none())
        {
            return;
        }
        let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let ctrl = |k| ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, k));
        if self.commands.is_some() || self.transform.is_some() || self.fragment.is_some() {
            return;
        }
        if self.confirm.is_none() && ctrl(Key::K) {
            self.commands(ctx);
            return;
        }
        if self.page != Page::Compose && self.confirm.is_none() && !self.edit_tags && ctrl(Key::H) {
            self.recent(ctx);
            return;
        }
        if self.confirm.is_none() && !self.edit_tags && key(Key::F11) {
            self.toggle_focus();
            return;
        }
        if key(Key::Escape) {
            if ctx.memory(|m| m.any_popup_open()) {
                ctx.memory_mut(|m| m.close_popup());
                return;
            }
            if let Some(Confirm::Icon(picker)) = &mut self.confirm {
                if picker.cancel_delete() {
                    return;
                }
            }
            if matches!(self.confirm, Some(Confirm::FileTags(_))) && ui::dismiss_suggestions(ctx) {
                return;
            }
            if self.confirm.take().is_none() && !ui::dismiss_suggestions(ctx) {
                if self.reviewing() && !self.edit_tags {
                    self.toggle_review(ctx);
                } else if self.focus_mode {
                    self.toggle_focus();
                } else {
                    self.back(ctx);
                }
            }
            return;
        }
        if self.confirm.is_some() || self.editing() {
            return;
        }
        if self.tab_keys(ctx) || self.undo_shortcut(ctx) || self.review_keys(ctx) {
            return;
        }
        if !self.trail.is_empty()
            && self.page != Page::Compose
            && ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowLeft))
        {
            self.previous_link();
        } else if !self.future.is_empty()
            && self.page != Page::Compose
            && ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowRight))
        {
            self.next_link();
        } else if ctrl(Key::Num0) {
            self.open_settings();
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::F)) {
            if self.page == Page::Search {
                self.focus = true;
            } else {
                self.open_search(String::new());
            }
        } else if self.page == Page::Search {
            if ctrl(Key::N) {
                self.navigate(Page::Compose);
            } else if ctrl(Key::F) {
                self.focus = true;
            }
        } else if self.page == Page::Tasks {
            if self.task_in_reader() && ctrl(Key::E) {
                self.edit_selected();
            } else if ctrl(Key::N) {
                self.new_planner_task();
            } else if ctrl(Key::F) {
                self.tasks.focus_search(ctx);
            }
        } else if self.page == Page::Tag {
            if ctrl(Key::N) {
                self.filter = Filter::All;
                self.filter_changed();
                self.navigate(Page::Compose);
            } else if ctrl(Key::F) {
                self.focus = true;
            }
        } else if matches!(self.page, Page::Gallery | Page::Files) {
            if ctrl(Key::N) {
                self.navigate(Page::Compose);
            } else if ctrl(Key::F) {
                if let Some(preview) = self.file_browser.preview.as_mut().filter(|p| !p.binary) {
                    self.focus = false;
                    preview.find(ctx);
                } else {
                    self.focus = true;
                }
            }
        } else if ctrl(Key::E) {
            self.edit_selected();
        } else if ctrl(Key::N) {
            self.navigate(Page::Compose);
        } else if ctrl(Key::F) {
            self.navigate(Page::List);
            self.focus = true;
        } else if self.page != Page::Compose && !self.edit_tags && !self.rows.is_empty() {
            if key(Key::ArrowDown) {
                if self.selected + 1 == self.rows.len() && self.more {
                    self.load_more();
                }
                self.range_anchor = None;
                self.choose_row((self.selected + 1).min(self.rows.len().saturating_sub(1)));
                self.previews.clear();
                self.scroll = true;
            } else if key(Key::ArrowUp) {
                self.range_anchor = None;
                if self.selected == 0 && self.first_row.is_some() {
                    self.load_newer();
                }
                self.choose_row(self.selected.saturating_sub(1));
                self.previews.clear();
                self.scroll = true;
            } else if key(Key::Enter) {
                self.navigate(Page::Detail);
            } else if self.page == Page::List
                && ctx.input(|i| i.events.contains(&egui::Event::Copy))
            {
                let id = egui::Id::new("query");
                let selecting = ctx.memory(|m| m.has_focus(id))
                    && egui::TextEdit::load_state(ctx, id)
                        .and_then(|s| s.cursor.char_range())
                        .is_some_and(|range| range.primary.index != range.secondary.index);
                if !selecting && !ui::fragments::has_selection(ctx) {
                    self.copy_selected(ctx);
                }
            }
        }
    }
}

impl eframe::App for App {
    #[cfg(windows)]
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        crate::file_export::clear();
        if let (Some(renderer), Some(gl)) = (self.cleartype.take(), gl) {
            renderer.destroy(gl);
        }
        if let Some(launch) = self.updates.launch.take() {
            // The new instance normally reactivates our tray window. Release
            // that window and its global shortcuts before asking Windows to start it.
            drop(self.shell.take());
            drop(self.writer.take());
            if let Err(e) = launch.open() {
                rfd::MessageDialog::new()
                    .set_title("Stash")
                    .set_description(format!("{e:#}"))
                    .show();
            }
        }
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        ui::TaskView::before_input(self, ctx);
        #[cfg(windows)]
        if self.updates.launch.is_some() {
            if !self.update_blocked() {
                return;
            }
            self.updates.launch = None;
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.updates.error = Some("Сначала сохраните черновики.".into());
        }
        self.poll_move();
        self.poll_backups(ctx);
        if self.backups.close_after_restore {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if self.importing() {
            self.poll_import(ctx);
            return;
        }
        if self.moving() {
            // Keep the modal responsive without blocking on the worker. Tray actions,
            // including captures, stay queued until we know which store is active.
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            ui::render(self, ctx);
            ui::settings_window(self, ctx);
            ctx.request_repaint_after(Duration::from_millis(80));
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.viewer = None;
            self.commands = None;
            self.transform = None;
            self.review.dialog = None;
            self.sources = Default::default();
            self.article = None;
            self.fragment = None;
            self.history = None;
            self.template_form = None;
            self.file_browser.dialog = None;
            self.settings = ui::Settings::default();
            if !self.tray && self.page == Page::Compose && self.live.pending() {
                self.flush_live(ctx);
            }
            if self.tray {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.hide(ctx);
            } else if self.any_draft() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.confirm = Some(Confirm::Quit);
            }
        }
        #[cfg(windows)]
        if let Some(message) = self.updates.poll(ctx) {
            if !self.settings.open {
                self.say(&message);
                if let Some(shell) = &self.shell {
                    shell.notify(&message, false);
                }
            }
        }
        self.poll_trash(ctx);
        #[cfg(windows)]
        self.poll_ocr();
        #[cfg(windows)]
        self.shell_events(ctx);
        #[cfg(windows)]
        if self.importing() {
            self.poll_import(ctx);
            return;
        }
        if self.next_reminder.is_some() {
            self.poll_reminders(ctx, chrono::Local::now().naive_local());
        }
        // A tray wake-up or child viewport still needs workers, timers,
        // hotkeys and links, but never the hidden library's input/layout.
        if self.hidden {
            self.poll_live(ctx, Instant::now());
            if self.quick.visible() || self.finder.visible() {
                ui::links::install(ctx, self.links.clone());
            }
        } else {
            self.before_editor_input(ctx);
            if !self.modal_open() {
                #[cfg(windows)]
                let own_drag = ui::recent_drag(ctx);
                #[cfg(not(windows))]
                let own_drag: Option<PathBuf> = None;
                let files = ctx.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .filter_map(|f| f.path.as_ref())
                        .filter(|path| Some(*path) != own_drag.as_ref())
                        .cloned()
                        .map(Incoming::File)
                        .collect()
                });
                self.receive_files(ctx, files);
            }
            self.keyboard(ctx);
            if self.importing() {
                self.poll_import(ctx);
                return;
            }
            ui::render(self, ctx);
            if self.importing() {
                return;
            }
            self.autosave(ctx, Instant::now());
            self.poll_live(ctx, Instant::now());
            ui::settings_window(self, ctx);
            #[cfg(windows)]
            ui::finish_drag(self, ctx);
            // Closing the modal, including via Esc or the tray, drops the preview.
            self.settings.preview.unwrap_or(self.theme).apply(ctx);
            if !self.settings.previewing_fonts() {
                let _ = ui::fonts::apply(ctx, &self.fonts);
            }
        }
        if self.moving() {
            self.finder.dismiss(ctx);
            self.quick.dismiss(ctx);
            ctx.request_repaint();
        } else if self.finder.visible() {
            let blocked = self.editing() || self.edit_tags || self.modal_open();
            let images = if self.finder.in_preview() {
                &mut self.reader_images
            } else {
                &mut self.thumbnails
            };
            let chosen = self.finder.show(
                ctx,
                &self.db.lock().unwrap(),
                &self.catalog.tags,
                images,
                blocked,
            );
            match chosen {
                Some(ui::FinderChoice::Entry(query, id)) => self.open_result(ctx, query, id),
                Some(ui::FinderChoice::File(id, index)) => {
                    self.open_target(crate::store::links::Target::File(id, index));
                    #[cfg(windows)]
                    self.show(ctx, self.page);
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
                Some(ui::FinderChoice::Search(query)) => {
                    self.open_search(query);
                    #[cfg(windows)]
                    self.show(ctx, self.page);
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
                None => {}
            }
        } else if self.quick.visible()
            && ui::quick_window(
                &mut self.quick,
                &mut self.db.lock().unwrap(),
                ctx,
                &self.catalog.tags,
                self.edit.as_ref().map(|edit| edit.original.id).or_else(|| {
                    self.rows
                        .get(self.selected)
                        .filter(|_| self.edit_tags)
                        .map(|e| e.id)
                }),
            )
        {
            self.changed();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        #[cfg(windows)]
        if self.importing() {
            crate::desktop::editor_window(0);
            return;
        }
        #[cfg(windows)]
        crate::file_export::retire_copies(|file| self.draft_paths().any(|path| path == file));
        #[cfg(windows)]
        self.start_ocr(ctx);
        #[cfg(windows)]
        crate::desktop::editor_window(
            if !self.hidden
                && (self.page == Page::Compose || self.accepts_typing(ctx))
                && !self.modal_open()
            {
                self.hwnd
            } else {
                0
            },
        );
    }
}

/// Live, explicit and file-backed saves must publish identical task Markdown.
/// Keep the editing buffer untouched so the caret and undo history stay valid.
fn prepared_body(
    body: &str,
    tags: &mut Vec<String>,
    previous: Option<(&Entry, bool)>,
    auto: bool,
) -> String {
    use crate::store::tasks;
    if previous.is_some_and(|(_, had)| had) && !tags.iter().any(|s| tasks::builtin(s)) {
        return tasks::unassign(body, tags);
    }
    if stash::snippets::language(body, tags).is_some() {
        return body.to_owned();
    }
    if previous.is_some_and(|(entry, had)| {
        !had && entry.tags.iter().any(|s| tasks::builtin(s)) && entry.manual_tags() == tags
    }) {
        return body.to_owned();
    }
    let body = tasks::prepare_entry(body, tags);
    ui::task_input::prepare(
        &body,
        previous.map(|(e, _)| e.body.as_str()),
        auto,
        chrono::Local::now().naive_local(),
    )
}

fn entry_section(body: &str, tags: &[String]) -> Filter {
    if stash::snippets::language(body, tags).is_some() {
        Filter::Snippets
    } else if crate::store::tasks::is_note(body) {
        Filter::Notes
    } else {
        Filter::All
    }
}

fn expand_ancestors(expanded: &mut HashSet<String>, path: &str) {
    for (end, _) in path.match_indices('/').take(stash::tags::MAX_DEPTH - 1) {
        expanded.insert(path[..end].to_lowercase());
    }
}

// Only remap tag filters, never matching text inside a quoted source value.
fn remap_query(query: &str, plan: &TagMove, catalog: &Catalog) -> String {
    let source = plan.from().to_lowercase();
    let remap = |path: &str| {
        // Removing the last child also removes any purely implicit ancestors.
        if (plan.is_delete() || plan.is_merge())
            && source
                .strip_prefix(&path.to_lowercase())
                .is_some_and(|rest| rest.starts_with('/'))
            && !catalog.contains_tag(path)
        {
            return Some(String::new());
        }
        plan.remap(path)
    };
    // Only coalesce filters affected by this merge. Leave unrelated terms
    // (including repeated ones) and their original spacing alone.
    let mut merged_filters = std::collections::HashMap::new();
    if plan.is_merge() {
        for path in query_tokens(query).filter_map(|t| t.strip_prefix('#')) {
            if let Some(mapped) = plan.remap(path) {
                merged_filters.insert(mapped.to_lowercase(), false);
            }
        }
    }
    let mut result = String::with_capacity(query.len());
    let mut removed = false;
    for chunk in query_chunks(query) {
        let token = chunk.trim_end();
        let Some(path) = token.strip_prefix('#').filter(|path| !path.is_empty()) else {
            result.push_str(chunk);
            continue;
        };
        // The original query may have required both paths. Keep one filter
        // when the two now refer to the same tag, regardless of their order.
        let mapped = remap(path);
        let updated = mapped.as_deref().unwrap_or(path);
        let duplicate = !merged_filters.is_empty()
            && merged_filters
                .get_mut(&updated.to_lowercase())
                .is_some_and(|seen| std::mem::replace(seen, true));
        if updated.is_empty() || duplicate {
            removed = true;
            continue;
        }
        result.push('#');
        result.push_str(updated);
        result.push_str(&chunk[token.len()..]);
    }
    if removed {
        result.truncate(result.trim_end().len());
    }
    result
}

pub(crate) fn copy_entry(ctx: &Context, entry: &Entry) -> Result<&'static str, &'static str> {
    copy_content(ctx, &entry.body, &entry.files)
}

pub(crate) fn copy_content(
    ctx: &Context,
    body: &str,
    files: &[crate::store::Attachment],
) -> Result<&'static str, &'static str> {
    if !body.is_empty() {
        ctx.copy_text(body.to_owned());
        return Ok("Текст скопирован");
    }
    #[cfg(windows)]
    {
        crate::file_export::copy_files(files)
            .map(|()| "Файлы скопированы")
            .map_err(|_| "Не удалось скопировать файлы")
    }
    #[cfg(not(windows))]
    {
        let _ = files;
        Err("Копирование файлов доступно в Windows")
    }
}

pub fn parse_tags(tags: &str) -> Vec<String> {
    let mut parsed: Vec<_> = tags
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|t| t.trim_start_matches('#'))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    stash::tags::expand_task_paths(&mut parsed);
    // The last explicit type wins, including when pasted as plain text.
    let is_task = |s: &String| crate::store::tasks::builtin(s);
    if parsed.iter().any(is_task) && parsed.iter().any(|t| stash::snippets::is_snippet(t)) {
        let task = parsed
            .iter()
            .rev()
            .find(|s| is_task(s) || stash::snippets::is_snippet(s))
            .is_some_and(is_task);
        parsed.retain(|s| {
            if task {
                !stash::snippets::is_snippet(s)
            } else {
                !is_task(s)
            }
        });
    }
    parsed
}

#[cfg(test)]
mod tests;
