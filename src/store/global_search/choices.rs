//! Built on demand, off the UI thread, and never written back to the library.
use super::{site_host, AtomicBool, Connection, OpenFlags, Ordering, Path, Result};
use std::collections::BTreeSet;

/// Only expose the values needed by the site and application picker.
/// Window titles, URL paths and local paths never become suggestions.
#[derive(Default)]
pub struct SourceChoices {
    pub sites: Vec<String>,
    pub apps: Vec<String>,
}

pub fn source_choices(root: &Path, cancel: &AtomicBool) -> Result<SourceChoices> {
    let db =
        Connection::open_with_flags(root.join("stash.sqlite3"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare(
        "SELECT app,url FROM capture_sources
         WHERE entry_id NOT IN (SELECT entry_id FROM shelves)",
    )?;
    let mut rows = stmt.query([])?;
    let mut sites = BTreeSet::new();
    let mut apps = BTreeSet::new();
    while let Some(row) = rows.next()? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(SourceChoices::default());
        }
        let app = row.get_ref(0)?.as_str()?.trim();
        if !app.is_empty()
            && app.len() <= 256
            && !app.contains('"')
            && !app.contains(char::is_control)
        {
            apps.insert(app.to_owned());
        }
        let url = row.get_ref(1)?.as_str()?;
        if url.starts_with("http://") || url.starts_with("https://") {
            if let Some(host) = site_host(url) {
                sites.insert(host);
            }
        }
    }
    Ok(SourceChoices {
        sites: sites.into_iter().collect(),
        apps: apps.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{CaptureSource, Draft, ShelfAction, Store};

    #[test]
    fn picker_is_explicit_unique_and_only_suggests_current_active_sources() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut ids = Vec::new();
        for (app, url) in [
            ("Google Chrome", "https://docs.example.org/a"),
            ("Google Chrome", "http://docs.example.org:8080/b"),
            ("", "https://second.test/secret"),
            ("Блокнот", ""),
            ("Archived", "https://archived.test/"),
            ("Trashed", "https://trashed.test/"),
        ] {
            ids.push(db.insert_captured(
                &Draft {
                    body: "Заметка".into(),
                    ..Default::default()
                },
                &CaptureSource {
                    app: app.into(),
                    title: "Private".into(),
                    url: url.into(),
                },
            )?);
        }
        db.change_shelf(&ids[4..5], ShelfAction::Archive, 1)?;
        db.change_shelf(&ids[5..], ShelfAction::Trash, 2)?;
        let choices = || source_choices(dir.path(), &AtomicBool::new(false));
        assert_eq!(choices()?.sites, ["docs.example.org", "second.test"]);
        assert_eq!(choices()?.apps, ["Google Chrome", "Блокнот"]);
        assert!(source_choices(dir.path(), &AtomicBool::new(true))?
            .apps
            .is_empty());
        db.forget_sources(ids[2])?;
        assert_eq!(choices()?.sites, ["docs.example.org"]);
        db.forget_all_sources()?;
        assert!(choices()?.sites.is_empty() && choices()?.apps.is_empty());
        Ok(())
    }
}
