//! Read a single saved object for the code tools. No title, linked notes,
//! searchable attachment snippets, or other metadata are part of the text.
use super::{Store, Target};
use crate::store::{copy_path, Attachment, TextReader, TextRequest};
use anyhow::{bail, ensure, Context, Result};

const MAX_INPUT: usize = 2 * 1024 * 1024;
const TOO_BIG: &str = "Для этой операции нужен текст до 2 МБ";

pub enum Source {
    File(Attachment),
    Snippet(String),
}

impl Store {
    pub fn code_source(&self, target: Target) -> Result<Source> {
        match target {
            Target::File(id, slot) => {
                let (folder,name,size):(String,String,u64)=self.db.query_row(
                    "SELECT e.folder,f.name,f.size FROM entries e JOIN files f ON f.entry_id=e.id
                     LEFT JOIN shelves s ON s.entry_id=e.id
                     WHERE e.id=? AND f.position=? AND s.trashed_at IS NULL",
                    (id,slot),|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
                ).context("Вложение недоступно")?;
                ensure!(size <= MAX_INPUT as u64, TOO_BIG);
                Ok(Source::File(Attachment {
                    path: copy_path(&self.folder_path(&folder)?, slot, &name),
                    name,
                    size,
                    width_pct: None,
                }))
            }
            Target::Snippet(id) => {
                let body: Option<String> = self
                    .db
                    .query_row(
                        "SELECT CASE WHEN length(CAST(c.body AS BLOB)) <= ? THEN c.body END
                     FROM entries e JOIN content c ON e.id=c.rowid
                     LEFT JOIN shelves s ON s.entry_id=e.id
                     WHERE e.id=? AND e.syntax IS NOT NULL AND s.trashed_at IS NULL",
                        (MAX_INPUT, id),
                        |r| r.get(0),
                    )
                    .context("Сниппет недоступен")?;
                Ok(Source::Snippet(body.context(TOO_BIG)?))
            }
            _ => bail!("Выберите файл или сниппет"),
        }
    }
}

impl Source {
    /// Decode saved files outside the database lock, respecting the same
    /// encoding checks, BOM stripping and page boundaries as the main viewer.
    pub fn read(self) -> Result<String> {
        let file = match self {
            Source::Snippet(text) => return Ok(text),
            Source::File(file) => file,
        };
        let mut reader = TextReader::open(&file)?;
        let mut text = String::new();
        let mut offset = 0;
        loop {
            let page = reader.read(TextRequest::Next(offset))?;
            ensure!(text.len() + page.text.len() <= MAX_INPUT, TOO_BIG);
            text.push_str(&page.text);
            if page.end == file.size {
                break;
            }
            offset = page.end;
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Incoming};

    #[test]
    fn code_sources_use_full_saved_data_without_titles() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        let path = temp.path().join("a.json");
        let text = " ".repeat(120_000) + "[1,2]";
        std::fs::write(&path, &text)?;
        let id = db.insert(&Draft {
            body: "[3,4]".into(),
            snippet_title: "Пример".into(),
            tags: vec!["snippets/json".into()],
            files: vec![Incoming::File(path)],
            ..Default::default()
        })?;
        assert_eq!(db.code_source(Target::File(id, 0))?.read()?, text);
        assert_eq!(db.code_source(Target::Snippet(id))?.read()?, "[3,4]");
        assert!(db.code_source(Target::File(id, 1)).is_err());
        Ok(())
    }
}
