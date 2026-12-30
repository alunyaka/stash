//! Portable, ordinary Markdown. No database or history is copied into the
//! export. Export owns a *new* directory and never merges files into a tree.
mod markdown;

use super::{
    links::{Links, Target},
    relocation, Attachment, Store,
};
use anyhow::{ensure, Context, Result};
use chrono::Local;
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Default)]
pub struct Progress {
    cancel: AtomicBool,
    entries: AtomicUsize,
    files: AtomicUsize,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn counts(&self) -> (usize, usize) {
        (
            self.entries.load(Ordering::Relaxed),
            self.files.load(Ordering::Relaxed),
        )
    }

    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Экспорт отменён");
        Ok(())
    }
}

struct Article {
    id: i64,
    section: &'static str,
    path: String,
    title: String,
    syntax: Option<String>,
    starred: bool,
    created: i64,
    targets: Vec<Target>,
    files: Vec<Attachment>,
}

struct Catalog<'a> {
    links: &'a Links,
    articles: Vec<Article>,
    // URL paths from index.md, including the task's optional fragment.
    locations: HashMap<Target, String>,
}

fn entry(t: Target) -> i64 {
    match t {
        Target::Note(id) | Target::Snippet(id) | Target::Task(id, _) | Target::File(id, _) => id,
    }
}

// Never derive directories from titles, tags, or attachment names. The
// numeric prefix makes every leaf unique on case-insensitive file systems
// and keeps it distinct from Windows device names (even e.g. COM¹.txt).
fn stem(text: &str) -> String {
    let mut name = String::new();
    for c in text.chars() {
        let c = if c.is_alphanumeric() || "._-".contains(c) {
            c
        } else {
            ' '
        };
        if c == ' ' && (name.is_empty() || name.ends_with(' ')) {
            continue;
        }
        if name.len() + c.len_utf8() > 100 {
            break;
        }
        name.push(c);
    }
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() {
        "Stash".into()
    } else {
        name.to_string()
    }
}

fn attachment_path(id: i64, pos: usize, file: &Attachment) -> String {
    let (base, ext) = file
        .name
        .rsplit_once('.')
        .filter(|(_, ext)| {
            !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        .map(|(base, ext)| (base, format!(".{ext}")))
        .unwrap_or((&file.name, String::new()));
    format!("attachments/{id}-{} {}{ext}", pos + 1, stem(base))
}

impl<'a> Catalog<'a> {
    fn read(store: &Store, links: &'a Links, archive: bool, progress: &Progress) -> Result<Self> {
        let mut objects: HashMap<i64, Vec<Target>> = HashMap::new();
        for item in links.items() {
            objects
                .entry(entry(item.target))
                .or_default()
                .push(item.target);
        }
        let mut articles = Vec::new();
        let mut locations = HashMap::new();
        let mut stmt = store.db.prepare(
            "SELECT e.id,e.created_at,e.starred,e.folder,e.syntax,coalesce(c.snippet_title,''),
                    substr(c.body,1,160),coalesce(s.archived,0)
             FROM entries e JOIN content c ON c.rowid=e.id LEFT JOIN shelves s ON s.entry_id=e.id
             WHERE s.trashed_at IS NULL AND (s.entry_id IS NULL OR ?1) ORDER BY e.id DESC",
        )?;
        let mut rows = stmt.query([archive])?;
        while let Some(row) = rows.next()? {
            progress.check()?;
            let id: i64 = row.get(0)?;
            let archived: bool = row.get(7)?;
            let syntax: Option<String> = row.get(4)?;
            let files = store.read_files(id, row.get::<_, Option<String>>(3)?.as_deref())?;
            let targets = objects.remove(&id).unwrap_or_default();
            let first = targets.first().and_then(|t| links.get(*t));
            let section = if archived {
                "archive"
            } else if syntax.is_some() {
                "snippets"
            } else {
                match first.map(|item| item.target) {
                    Some(Target::Task(..)) => "tasks",
                    Some(Target::File(..)) => "files",
                    _ => "notes",
                }
            };
            let name = row.get_ref(5)?.as_str()?;
            let start = row.get_ref(6)?.as_str()?;
            let title = if !name.trim().is_empty() {
                name.to_owned()
            } else if let Some(item) = first {
                item.title.clone()
            } else if let Some(line) = start.trim_start().lines().next() {
                line.trim_start_matches('#').trim().to_owned()
            } else {
                files
                    .first()
                    .map_or_else(|| format!("Запись {id}"), |f| f.name.clone())
            };
            let path = format!("{section}/{id} {}.md", stem(&title));
            for target in &targets {
                let url = match *target {
                    Target::Task(_, marker) => format!("{}#task-{marker}", markdown::url(&path)),
                    Target::File(..) => continue,
                    _ => markdown::url(&path),
                };
                locations.insert(*target, url);
            }
            for (pos, file) in files.iter().enumerate() {
                locations.insert(
                    Target::File(id, pos),
                    markdown::url(&attachment_path(id, pos, file)),
                );
            }
            articles.push(Article {
                id,
                section,
                path,
                title,
                syntax,
                targets,
                files,
                created: row.get(1)?,
                starred: row.get(2)?,
            });
        }
        Ok(Self {
            links,
            articles,
            locations,
        })
    }
}

fn copy_attachment(file: &Attachment, dest: &Path, progress: &Progress) -> Result<()> {
    let dir = file.path.parent().context("Нет папки вложений")?;
    ensure!(
        relocation::real_dir(dir)? && relocation::regular_file(&file.path)?,
        "Вложение недоступно или является ссылкой"
    );
    let mut src = File::open(&file.path)?;
    ensure!(
        src.metadata()?.len() == file.size,
        "Размер вложения изменился"
    );
    let mut out = File::create_new(dest)?;
    let mut bytes = [0u8; 64 * 1024];
    let mut left = file.size;
    while left > 0 {
        progress.check()?;
        let n = left.min(bytes.len() as u64) as usize;
        src.read_exact(&mut bytes[..n])?;
        out.write_all(&bytes[..n])?;
        left -= n as u64;
    }
    ensure!(src.read(&mut bytes)? == 0, "Размер вложения изменился");
    out.sync_all()?;
    progress.files.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

fn write_text(dest: &Path, body: &str) -> Result<()> {
    let mut file = File::create_new(dest)?;
    file.write_all(body.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// Call on a worker with the current immutable link snapshot. Stash pauses
/// library mutations during export, including storage moves and restores.
pub fn run(
    root: &Path,
    parent: &Path,
    links: &Links,
    archive: bool,
    progress: &Progress,
) -> Result<PathBuf> {
    progress.check()?;
    ensure!(
        relocation::real_dir(parent)?,
        "Выберите обычную папку, а не ссылку"
    );
    let selected = parent;
    let parent = parent.canonicalize()?;
    ensure!(
        !parent.starts_with(root.canonicalize()?),
        "Выберите папку вне хранилища Stash"
    );
    ensure!(
        relocation::regular_file(&root.join("stash.sqlite3"))?
            && relocation::real_dir(&root.join("attachments"))?,
        "Экспорт из хранилища со ссылками недоступен"
    );
    let store = Store {
        db: Connection::open_with_flags(
            root.join("stash.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?,
        attachments: root.join("attachments"),
    };
    store.db.execute_batch("BEGIN DEFERRED")?;
    let catalog = Catalog::read(&store, links, archive, progress)?;
    let prefix = format!("Stash {} ", Local::now().format("%Y-%m-%d %H-%M-%S"));
    // A partial tree belongs solely to this operation and is dropped on
    // cancellation, error, or panic. A completed directory survives restarts.
    let folder = tempfile::Builder::new()
        .prefix(&prefix)
        .tempdir_in(&parent)?;
    let output = folder.path();
    let mut directories = std::collections::HashSet::new();
    let mut content = store
        .db
        .prepare("SELECT body,tags FROM content WHERE rowid=?")?;
    for article in &catalog.articles {
        progress.check()?;
        if directories.insert(article.section) {
            fs::create_dir(output.join(article.section))?;
        }
        for (pos, file) in article.files.iter().enumerate() {
            if directories.insert("attachments") {
                fs::create_dir(output.join("attachments"))?;
            }
            let dest = output.join(attachment_path(article.id, pos, file));
            copy_attachment(file, &dest, progress)
                .with_context(|| format!("Не удалось скопировать «{}»", file.name))?;
        }
        let (body, tags): (String, String) =
            content.query_row([article.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let images = if !article.files.is_empty()
            && (body.contains("stash-image:") || body.contains("stash-file:"))
        {
            store.article_images(article.id)?
        } else {
            Vec::new()
        };
        let md = catalog.markdown(article, &body, &tags, &images);
        write_text(&output.join(&article.path), &md)?;
        progress.entries.fetch_add(1, Ordering::Relaxed);
    }
    progress.check()?;
    write_text(&output.join("index.md"), &catalog.index())?;
    progress.check()?;
    // Keep the user's original path spelling for Explorer (no verbatim prefix).
    let path = selected.join(output.file_name().context("Нет имени папки экспорта")?);
    let _ = folder.keep();
    Ok(path)
}

#[cfg(test)]
mod tests;
