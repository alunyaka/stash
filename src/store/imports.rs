//! A save has three phases. Snapshot the destination on the database thread,
//! copy + index new files without a database handle, then publish in one short
//! transaction. Appending keeps existing files and their slot identities.
mod merge;
use super::*;
use rusqlite::{Transaction, TransactionBehavior};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tempfile::{TempDir, TempPath};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SaveTo {
    New,
    Edit(i64),
    Append(i64),
    LinkedTask(i64),
    PlacedTask(Option<i64>, planner::Location),
}

const CONFLICT: &str =
    "Запись изменилась во время редактирования. Скопируйте свои правки и откройте её заново.";

struct Plan {
    editor: Option<bool>,
    destination: SaveTo,
    root: PathBuf,
    previous: Option<String>,
    originals: Vec<Attachment>,
    sources: Vec<merge::Source>,
    snippet_source: Option<(links::Target, Option<usize>)>,
    capture: Option<CaptureSource>,
    article: bool,
    images: Vec<(usize, String)>,
    record_paths: bool,
    // Retaining the entire prefix avoids disturbing existing OCR, image widths,
    // manual links, bookmarks, renamed files and the attachment search index.
    retain: bool,
    budget: usize,
}

#[derive(Default)]
struct Staged {
    dir: Option<TempDir>,
    files: Vec<Attachment>,
    paths: Vec<(usize, String)>,
    text: String,
    // If SQL fails, roll back files moved from staging to an existing folder.
    published: Vec<TempPath>,
}

pub struct ImportPlan {
    plan: Plan,
    draft: Arc<Draft>,
}

pub struct ReadyImport {
    plan: Plan,
    draft: Arc<Draft>,
    staged: Staged,
}

impl Store {
    /// Never leave an orphaned snippet or silently drop its source if the
    /// selected file/entry has since been removed from the library.
    pub fn insert_linked_snippet(
        &mut self,
        draft: &Draft,
        source: links::Target,
        line: Option<usize>,
    ) -> Result<i64> {
        ensure!(
            draft.files.is_empty() && TagIndex::new(&draft.body, &draft.tags).syntax.is_some(),
            "Для фрагмента нужен текстовый сниппет"
        );
        let mut plan = self.plan(SaveTo::New, draft)?;
        plan.snippet_source = Some((source, line));
        plan.commit(self, draft, None, Staged::default())
    }

    /// One explicitly captured selection. The text and optional origin are
    /// committed together, never copied into one another.
    pub fn insert_captured(&mut self, draft: &Draft, source: &CaptureSource) -> Result<i64> {
        ensure!(draft.files.is_empty(), "Для захвата нужен выделенный текст");
        let mut plan = self.plan(SaveTo::New, draft)?;
        plan.capture = Some(source.clone());
        plan.commit(self, draft, None, Staged::default())
    }

    /// The caller validates and decodes each PNG and applies the user's
    /// source preferences. Commit the body, images and metadata together.
    pub fn plan_article(
        &self,
        draft: Arc<Draft>,
        source: CaptureSource,
        tokens: Vec<String>,
    ) -> Result<ImportPlan> {
        ensure!(
            draft.files.len() == tokens.len()
                && draft
                    .files
                    .iter()
                    .all(|file| matches!(file, Incoming::Png(_))),
            "Для каждой иллюстрации статьи нужен PNG"
        );
        let mut seen = HashSet::new();
        ensure!(
            tokens
                .iter()
                .all(|token| valid_article_token(token) && seen.insert(token)),
            "Неверные или повторяющиеся идентификаторы иллюстраций"
        );
        let mut import = self.plan_import(SaveTo::New, draft)?;
        import.plan.article = true;
        import.plan.capture = Some(source);
        import.plan.images = tokens.into_iter().enumerate().collect();
        Ok(import)
    }

    pub fn plan_import(&self, destination: SaveTo, draft: Arc<Draft>) -> Result<ImportPlan> {
        let plan = self.plan(destination, &draft)?;
        Ok(ImportPlan { plan, draft })
    }

    /// The public editing API for UI snapshots. Check the original inside the
    /// write transaction, even if all files are unchanged.
    pub fn update_checked(&mut self, original: &Entry, draft: &Draft) -> Result<()> {
        self.save_sync(SaveTo::Edit(original.id), draft, Some(original))?;
        Ok(())
    }

    pub(super) fn save_sync(
        &self,
        destination: SaveTo,
        draft: &Draft,
        original: Option<&Entry>,
    ) -> Result<i64> {
        let plan = self.plan(destination, draft)?;
        let staged = plan.copy(draft, &AtomicBool::new(false))?;
        plan.commit(self, draft, original, staged)
    }

    fn plan(&self, destination: SaveTo, draft: &Draft) -> Result<Plan> {
        ensure!(
            !draft.body.trim().is_empty() || !draft.files.is_empty(),
            "Пустая запись"
        );
        let mut positions = HashSet::new();
        let mut tokens = HashSet::new();
        ensure!(
            draft.inline.iter().all(|(position, token)| {
                *position < draft.files.len()
                    && positions.insert(*position)
                    && valid_article_token(token)
                    && tokens.insert(token)
            }),
            "Некорректные ссылки на вложения"
        );
        let mut plan = Plan {
            editor: None,
            destination,
            root: self.attachments.clone(),
            previous: None,
            originals: Vec::new(),
            sources: Vec::new(),
            snippet_source: None,
            capture: None,
            article: false,
            images: draft.inline.clone(),
            record_paths: false,
            retain: false,
            budget: ENTRY_INDEX_LIMIT,
        };
        let id = match destination {
            SaveTo::New | SaveTo::LinkedTask(_) | SaveTo::PlacedTask(..) => return Ok(plan),
            SaveTo::Append(_) if draft.files.is_empty() => return Ok(plan),
            SaveTo::Edit(id) | SaveTo::Append(id) => id,
        };
        plan.previous = self
            .db
            .query_row("SELECT folder FROM entries WHERE id=?", [id], |r| r.get(0))
            .context("Не удалось найти запись")?;
        plan.originals = self.read_files(id, plan.previous.as_deref())?;
        if matches!(destination, SaveTo::Append(_)) {
            // Quick capture positions start at zero in the popup, but the
            // transaction appends files after the existing note's last file.
            for (index, _) in &mut plan.images {
                *index += plan.originals.len();
            }
        } else if !plan.images.is_empty() {
            // Existing bindings already follow their files during commit,
            // including after removals or reordering.
            let existing: HashSet<_> = self
                .article_images(id)?
                .into_iter()
                .map(|(_, token)| token)
                .collect();
            plan.images.retain(|(_, token)| !existing.contains(token));
        }
        plan.retain = matches!(destination, SaveTo::Append(_))
            || (plan.originals.len() <= draft.files.len()
                && plan.originals.iter().zip(&draft.files).all(
                    |(old, input)| matches!(input, Incoming::File(path) if path == &old.path),
                ));
        if plan.retain && plan.previous.is_some() && !plan.added(draft).is_empty() {
            let used: usize = self.db.query_row(
                "SELECT length(CAST(file_text AS BLOB)) FROM content WHERE rowid=?",
                [id],
                |r| r.get(0),
            )?;
            plan.budget = ENTRY_INDEX_LIMIT.saturating_sub(used);
        }
        Ok(plan)
    }
}

impl ImportPlan {
    /// Opt in per save, before the worker copies any new attachments.
    /// Merging creates internal copies and never records new origins.
    pub fn record_paths(mut self, enabled: bool) -> Self {
        self.plan.record_paths = enabled && self.plan.sources.is_empty();
        self
    }

    pub fn draft(&self) -> Arc<Draft> {
        self.draft.clone()
    }

    /// This phase does no database work. Dropping its result cancels a save.
    pub fn stage(self, cancel: &AtomicBool) -> Result<ReadyImport> {
        ensure!(!cancel.load(Ordering::Relaxed), "Сохранение отменено");
        let staged = self.plan.copy(&self.draft, cancel)?;
        Ok(ReadyImport {
            plan: self.plan,
            draft: self.draft,
            staged,
        })
    }
}

impl ReadyImport {
    /// Read back the editor baseline inside the publication transaction.
    /// If this fails, neither the write nor its checkpoint deletion commits.
    pub fn commit_editor(
        mut self,
        store: &mut Store,
        original: Option<&Entry>,
        remember: bool,
    ) -> Result<Entry> {
        ensure!(
            matches!(self.plan.destination, SaveTo::Edit(_)) == original.is_some(),
            "Нет исходной версии записи"
        );
        self.plan.editor = Some(remember);
        self.plan.commit_with(
            store,
            &self.draft,
            original,
            self.staged,
            Store::editor_entry,
        )
    }

    pub fn commit(self, store: &mut Store, original: Option<&Entry>) -> Result<i64> {
        ensure!(
            matches!(self.plan.destination, SaveTo::Edit(_)) == original.is_some(),
            "Нет исходной версии записи"
        );
        self.plan.commit(store, &self.draft, original, self.staged)
    }
}

impl Plan {
    fn first(&self) -> usize {
        if self.retain {
            self.originals.len()
        } else {
            0
        }
    }

    fn added<'a>(&self, draft: &'a Draft) -> &'a [Incoming] {
        let skip = if matches!(self.destination, SaveTo::Edit(_)) {
            self.first()
        } else {
            0
        };
        &draft.files[skip..]
    }

    fn copy(&self, draft: &Draft, cancel: &AtomicBool) -> Result<Staged> {
        let mut staged = Staged::default();
        let inputs = self.added(draft);
        if inputs.is_empty() {
            return Ok(staged);
        }
        ensure!(
            relocation::real_dir(&self.root)?,
            "Некорректная папка вложений"
        );
        let dir = tempfile::Builder::new()
            .prefix("stash-")
            .rand_bytes(16)
            .tempdir_in(&self.root)?;
        let originals: HashMap<_, _> = self
            .originals
            .iter()
            .map(|f| (f.path.as_path(), f))
            .collect();
        let managed = self
            .record_paths
            .then(|| self.root.canonicalize().ok())
            .flatten();
        let mut budget = self.budget;
        for (i, input) in inputs.iter().enumerate() {
            ensure!(!cancel.load(Ordering::Relaxed), "Сохранение отменено");
            let original = match input {
                Incoming::File(path) => originals.get(path.as_path()).copied(),
                Incoming::Png(_) => None,
            };
            let position = self.first() + i;
            let file = save_file(dir.path(), position, input, original, cancel)?;
            if let (Some(root), None, Incoming::File(path)) = (&managed, original, input) {
                if let Some(path) = origins::external_path(root, path) {
                    staged.paths.push((position, path));
                }
            }
            staged.text.push_str(&file.name);
            staged.text.push('\n');
            if matches!(input, Incoming::File(_)) && budget > 0 {
                index_file(&file.path, &mut budget, &mut staged.text)?;
            }
            staged.files.push(file);
        }
        staged.dir = Some(dir);
        Ok(staged)
    }

    fn validate(&self, store: &Store, id: i64, original: Option<&Entry>) -> Result<()> {
        let current: Option<String> = store
            .db
            .query_row("SELECT folder FROM entries WHERE id=?", [id], |r| r.get(0))
            .context(CONFLICT)?;
        ensure!(
            current == self.previous && store.read_files(id, current.as_deref())? == self.originals,
            CONFLICT
        );
        if let Some(old) = original {
            ensure!(old.id == id && old.files == self.originals, CONFLICT);
            let unchanged = store
                .db
                .prepare_cached(
                    "SELECT 1 FROM entries e JOIN content c ON c.rowid=e.id
                 LEFT JOIN shelves s ON s.entry_id=e.id
                 WHERE e.id=? AND s.trashed_at IS NULL AND e.starred=? AND e.syntax IS ?
                   AND c.body=? AND c.tags=? AND coalesce(c.snippet_title,'')=?
                   AND coalesce(e.manual_tag_count,?)=?",
                )?
                .exists(params![
                    id,
                    old.starred,
                    old.syntax,
                    old.body,
                    old.tags.join("\n"),
                    old.snippet_title,
                    old.tags.len(),
                    old.manual_tags().len()
                ])?;
            ensure!(unchanged, CONFLICT);
        }
        Ok(())
    }

    fn commit(
        self,
        store: &Store,
        draft: &Draft,
        original: Option<&Entry>,
        staged: Staged,
    ) -> Result<i64> {
        self.commit_with(store, draft, original, staged, |_, id| Ok(id))
    }

    fn commit_with<T>(
        mut self,
        store: &Store,
        draft: &Draft,
        original: Option<&Entry>,
        mut staged: Staged,
        finish: impl FnOnce(&Store, i64) -> Result<T>,
    ) -> Result<T> {
        ensure!(store.attachments == self.root, "Изменилось хранилище");
        let append = self.retain && self.previous.is_some();
        let folder = if append {
            self.previous.as_deref()
        } else if let Some(dir) = &staged.dir {
            Some(
                dir.path()
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("Не удалось создать папку вложений")?,
            )
        } else {
            None
        };
        // Explicit editor and quick-entry tags also work before the first
        // save. Preserve imported articles, raw captures, and merge sources.
        let body = if self.capture.is_some()
            || !self.sources.is_empty()
            || matches!(self.destination, SaveTo::Append(_))
            || original.is_some_and(|old| {
                old.tags.iter().any(|s| tasks::builtin(s))
                    && !tasks::primary(&old.body, &old.tags)
                    && old.manual_tags() == draft.tags
            }) {
            // A pre-existing user #tasks label is not a conversion request.
            std::borrow::Cow::Borrowed(draft.body.as_str())
        } else {
            tasks::prepared(&draft.body, &draft.tags)
        };
        let prepared = if matches!(self.destination, SaveTo::Append(_)) {
            None
        } else {
            let tags = TagIndex::new(&body, &draft.tags);
            let title = if tags.syntax.is_some() {
                draft.snippet_title.trim()
            } else {
                ""
            };
            ensure!(
                !title.contains(['\r', '\n', '\0']),
                "Название должно занимать одну строку"
            );
            Some((tags, title))
        };
        let tx = Transaction::new_unchecked(&store.db, TransactionBehavior::Immediate)?;
        let mut file_labels = Vec::new();
        let mut reconcile = false;
        for source in &self.sources {
            source.archive(store, draft, &self.originals)?;
            source.copy_tags(&tx, &mut file_labels)?;
        }
        let id = match self.destination {
            SaveTo::Append(id) => {
                if !draft.files.is_empty() {
                    self.validate(store, id, None)?;
                }
                // Read the latest text only now. Concurrent text-only edits may
                // have completed while staging the user's attachments.
                super::quick_append::append_text(&tx, id, draft)?;
                if !draft.files.is_empty() {
                    tx.execute("UPDATE entries SET folder=? WHERE id=?", (folder, id))?;
                    tx.execute(
                        "UPDATE content SET file_text=file_text||char(10)||? WHERE rowid=?",
                        params![staged.text, id],
                    )?;
                }
                id
            }
            SaveTo::New | SaveTo::Edit(_) | SaveTo::LinkedTask(_) | SaveTo::PlacedTask(..) => {
                let (tags, title) = prepared.context("Не удалось подготовить запись")?;
                if let SaveTo::Edit(id) = self.destination {
                    self.validate(store, id, original)?;
                    if self.editor != Some(false) {
                        versions::remember(
                            &tx,
                            id,
                            &body,
                            Some(title),
                            &tags.labels,
                            tags.manual_count,
                        )?;
                    }
                    links::move_tasks(&tx, id, &body, &tags)?;
                    tx.execute(
                        "UPDATE entries SET starred=?,folder=?,manual_tag_count=?,syntax=? WHERE id=?",
                        params![draft.starred, folder, tags.manual_count, tags.syntax, id],
                    )?;
                    if tags.syntax.is_none() {
                        reminders::transfer_claim(&tx, id, &body)?;
                    }
                    let n = tx.execute(
                        "UPDATE content SET body=?,tags=?,tag_keys=?,snippet_title=?,
                         file_text=CASE WHEN NOT ?5 THEN ?6 WHEN ?6='' THEN file_text
                                        ELSE file_text||char(10)||?6 END WHERE rowid=?7",
                        params![
                            body.as_ref(),
                            tags.labels,
                            tags.keys,
                            title,
                            append,
                            staged.text,
                            id
                        ],
                    )?;
                    ensure!(n == 1, "Не удалось обновить содержимое записи");
                    reconcile = original.is_none_or(|old| tags.labels != old.tags.join("\n"));
                    if !self.retain {
                        let slots = links::move_files(&tx, id, &self.originals, &draft.files)?;
                        // Read origins only under the write lock. An earlier
                        // snapshot could revive a source the user just erased.
                        if !slots.is_empty() {
                            for (old, token) in store.article_images(id)? {
                                if let Some(&next) = slots.get(&old) {
                                    self.images.push((next, token));
                                }
                            }
                            for (old, path) in origins::paths(&tx, id)? {
                                if let Some(&next) = slots.get(&old) {
                                    staged.paths.push((next, path));
                                }
                            }
                        }
                        for (old, labels) in file_tags::for_entry(&tx, id)? {
                            if let Some(&next) = slots.get(&old) {
                                file_labels.push((next, labels));
                            } else {
                                reconcile = true;
                            }
                        }
                        tx.execute("DELETE FROM files WHERE entry_id=?", [id])?;
                        if let Some(old) = &self.previous {
                            tx.execute("INSERT INTO pending_removal(folder) VALUES (?)", [old])?;
                        }
                    }
                    id
                } else {
                    tx.execute(
                        "INSERT INTO entries(starred,folder,manual_tag_count,syntax) VALUES (?,?,?,?)",
                        params![draft.starred, folder, tags.manual_count, tags.syntax],
                    )?;
                    let id = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO content(rowid,body,tags,file_text,tag_keys,snippet_title) VALUES (?,?,?,?,?,?)",
                        params![id, body.as_ref(), tags.labels, staged.text, tags.keys, title],
                    )?;
                    id
                }
            }
        };
        if self.article {
            tx.execute("INSERT INTO saved_articles(entry_id) VALUES(?)", [id])?;
        }
        if let SaveTo::PlacedTask(_, loc) = self.destination {
            planner::assign(&tx, id, loc)?;
        }
        if let SaveTo::LinkedTask(parent) | SaveTo::PlacedTask(Some(parent), _) = self.destination {
            embedded::append(&tx, parent, id)?;
        }
        if let Some((source, line)) = self.snippet_source {
            links::connect_snippet(&tx, id, source, line)?;
        }
        if !staged.files.is_empty() {
            let existing = self
                .previous
                .as_deref()
                .filter(|_| append)
                .map(|name| store.folder_path(name))
                .transpose()?;
            staged.publish(&tx, id, self.first(), existing.as_deref())?;
        }
        for (pos, labels) in file_labels {
            file_tags::write(&tx, id, pos, &labels)?;
        }
        if reconcile {
            tag_icons::reconcile(&tx, None)?;
        }
        origins::save(&tx, id, self.capture.as_ref(), &staged.paths)?;
        article_images::save(&tx, id, &self.images)?;
        if self.editor.is_some() {
            let slot = match self.destination {
                SaveTo::New => 0,
                SaveTo::Edit(id) => id,
                SaveTo::Append(_) | SaveTo::LinkedTask(_) | SaveTo::PlacedTask(..) => {
                    anyhow::bail!("Нельзя применить автосохранение к дополнению")
                }
            };
            tx.execute("DELETE FROM editor_drafts WHERE slot=?", [slot])?;
        }
        let value = finish(store, id)?;
        tx.commit()?;
        if !append {
            if let Some(dir) = staged.dir {
                let _ = dir.keep();
            }
        }
        for path in &mut staged.published {
            path.disable_cleanup(true);
        }
        if !self.retain && self.previous.is_some() {
            let _ = store.retry_removals();
        }
        Ok(value)
    }
}

impl Staged {
    fn publish(
        &mut self,
        tx: &Transaction<'_>,
        id: i64,
        first: usize,
        target: Option<&Path>,
    ) -> Result<()> {
        if let Some(dir) = target {
            ensure!(relocation::real_dir(dir)?, "Некорректная папка вложений");
        }
        for (i, file) in self.files.iter().enumerate() {
            let position = first + i;
            tx.execute(
                "INSERT INTO files(entry_id,position,name,size) VALUES (?,?,?,?)",
                params![id, position, file.name, file.size],
            )?;
            if let Some(width) = file.width_pct {
                tx.execute(
                    "INSERT INTO image_layout VALUES(?,?,?)",
                    params![id, position, width],
                )?;
            }
            if let Some(dir) = target {
                let path = copy_path(dir, position, &file.name);
                TempPath::try_from_path(file.path.clone())?.persist_noclobber(&path)?;
                self.published.push(TempPath::try_from_path(path)?);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
