//! Saved searches belong to this library. Store a query, never a snapshot of
//! its matches. Only queries the user explicitly confirms enter the history.
use super::{Connection, Local, Query, Result, Store};
use anyhow::ensure;
use rusqlite::params;

const RECENT_LIMIT: usize = 20;
pub const NAME_LIMIT: usize = 80;

pub(in crate::store) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS saved_searches (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             name TEXT NOT NULL, name_key TEXT NOT NULL UNIQUE,
             query TEXT NOT NULL, pinned INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS search_history (
             id INTEGER PRIMARY KEY, query TEXT NOT NULL UNIQUE
         );
         CREATE TABLE IF NOT EXISTS search_settings (
             id INTEGER PRIMARY KEY CHECK (id=1), remember INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO search_settings VALUES(1,1);",
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    pub query: String,
    pub pinned: bool,
}

#[derive(Default)]
pub struct SavedSearches {
    pub collections: Vec<Collection>,
    pub recent: Vec<String>,
    pub remember: bool,
}

fn validate(raw: &str) -> Result<()> {
    ensure!(!raw.is_empty(), "Введите поисковый запрос");
    ensure!(
        !raw.chars().any(char::is_control),
        "Запрос должен занимать одну строку"
    );
    Query::parse(raw, Local::now().date_naive())?;
    Ok(())
}

impl Store {
    pub fn saved_searches(&self) -> Result<SavedSearches> {
        let collections = self
            .db
            .prepare(
                "SELECT id,name,query,pinned FROM saved_searches ORDER BY pinned DESC,name_key",
            )?
            .query_map([], |r| {
                Ok(Collection {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    query: r.get(2)?,
                    pinned: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let recent = self
            .db
            .prepare("SELECT query FROM search_history ORDER BY id DESC LIMIT ?")?
            .query_map([RECENT_LIMIT], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let remember =
            self.db
                .query_row("SELECT remember FROM search_settings WHERE id=1", [], |r| {
                    r.get(0)
                })?;
        Ok(SavedSearches {
            collections,
            recent,
            remember,
        })
    }

    pub fn save_search(
        &self,
        id: Option<i64>,
        name: &str,
        query: &str,
        pinned: bool,
    ) -> Result<()> {
        let name = name.trim();
        let query = query.trim();
        ensure!(
            !name.is_empty()
                && name.chars().count() <= NAME_LIMIT
                && !name.chars().any(char::is_control),
            "Введите название до {NAME_LIMIT} символов"
        );
        validate(query)?;
        let key = name.to_lowercase();
        let duplicate: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM saved_searches WHERE name_key=?1 AND id IS NOT ?2)",
            (&key, id),
            |r| r.get(0),
        )?;
        ensure!(!duplicate, "Уже есть подборка с таким названием");
        if let Some(id) = id {
            let count = self.db.execute(
                "UPDATE saved_searches SET name=?,name_key=?,query=?,pinned=? WHERE id=?",
                params![name, key, query, pinned, id],
            )?;
            ensure!(count == 1, "Подборка удалена");
        } else {
            self.db.execute(
                "INSERT INTO saved_searches(name,name_key,query,pinned) VALUES(?,?,?,?)",
                params![name, key, query, pinned],
            )?;
        }
        Ok(())
    }

    pub fn pin_search(&self, id: i64, pinned: bool) -> Result<()> {
        let count = self.db.execute(
            "UPDATE saved_searches SET pinned=? WHERE id=?",
            (pinned, id),
        )?;
        ensure!(count == 1, "Подборка удалена");
        Ok(())
    }

    pub fn delete_search(&self, id: i64) -> Result<()> {
        self.db
            .execute("DELETE FROM saved_searches WHERE id=?", [id])?;
        Ok(())
    }

    pub fn remember_search(&self, raw: &str) -> Result<()> {
        let query = raw.trim();
        // A confirmed source query may contain a private title, URL or path.
        // Persist it only if the user explicitly creates a saved search.
        if super::uses_sources(query) || validate(query).is_err() {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO search_history(query)
             SELECT ? FROM search_settings WHERE id=1 AND remember=1",
            [query],
        )?;
        tx.execute(
            "DELETE FROM search_history WHERE id NOT IN
                    (SELECT id FROM search_history ORDER BY id DESC LIMIT ?)",
            [RECENT_LIMIT],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Clearing is also available without opting out of future history.
    pub fn clear_search_history(&self, remember: bool) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM search_history", [])?;
        tx.execute(
            "UPDATE search_settings SET remember=? WHERE id=1",
            [remember],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Draft;

    #[test]
    fn saved_queries_are_dynamic_and_only_the_query_definition_is_deleted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        {
            let db = Store::open(dir.path())?;
            db.save_search(None, "Все", "*", false)?;
            db.save_search(None, " Сигнатуры ", "lang:yara", true)?;
            assert!(db
                .save_search(None, "СИГНАТУРЫ", "lang:rust", false)
                .is_err());
            assert!(db.save_search(None, "Дата", "after:abc", false).is_err());
            assert!(db.save_search(None, "", "note", true).is_err());
        }
        let mut db = Store::open(dir.path())?;
        let defs = db.saved_searches()?.collections;
        assert_eq!(defs[0].name, "Сигнатуры");
        let id = defs[0].id;
        db.save_search(Some(id), "Заметки", "type:note", true)?;
        db.pin_search(id, false)?;
        let defs = db.saved_searches()?.collections;
        assert_eq!(defs[1].name, "Заметки");
        assert!(!defs[1].pinned);
        let q = &defs[1].query;
        assert!(super::super::tests::search(&db, q)?.is_empty());
        db.insert(&Draft {
            body: "Первая запись".into(),
            ..Draft::default()
        })?;
        assert_eq!(super::super::tests::search(&db, q)?.len(), 1);
        db.delete_search(id)?;
        assert_eq!(db.saved_searches()?.collections.len(), 1);
        assert_eq!(db.catalog()?.notes, 1);
        Ok(())
    }

    #[test]
    fn source_filters_stay_out_of_recent_queries_but_can_be_explicitly_saved() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        db.remember_search("обычный запрос")?;
        for query in [
            "site:example.org",
            r#"type:note App:"Google Chrome""#,
            r#"текст #tag SOURCE:"C:\Users\Me\My documents""#,
            "has:source",
            "source:",
        ] {
            db.remember_search(query)?;
        }
        let query = "site:example.org app:chrome";
        db.save_search(None, "Работа", query, true)?;
        drop(db);
        let db = Store::open(dir.path())?;
        let saved = db.saved_searches()?;
        assert_eq!(saved.recent, ["обычный запрос"]);
        assert_eq!(saved.collections[0].query, query);
        Ok(())
    }

    #[test]
    fn history_is_bounded_deduplicated_and_can_be_disabled_across_restarts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        for i in 0..=RECENT_LIMIT {
            db.remember_search(&format!("запрос {i}"))?;
        }
        db.remember_search(" запрос 2 ")?;
        let history = db.saved_searches()?.recent;
        assert_eq!(history.len(), RECENT_LIMIT);
        assert_eq!(history[0], "запрос 2");
        assert!(!history.contains(&"запрос 0".into()));
        db.clear_search_history(false)?;
        drop(db);
        let db = Store::open(dir.path())?;
        db.remember_search("не хранить")?;
        assert!(db.saved_searches()?.recent.is_empty());
        db.clear_search_history(true)?;
        db.remember_search("снова")?;
        assert_eq!(db.saved_searches()?.recent, ["снова"]);
        Ok(())
    }
}
