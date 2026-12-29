//! An article's Markdown points to local attachments by opaque, entry-scoped
//! tokens. Renaming a file never changes a link or embeds a filesystem path.
use super::*;
use pulldown_cmark::{Event, Tag};
use rusqlite::Transaction;
use std::ops::Range;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS article_images (
             entry_id INTEGER NOT NULL, position INTEGER NOT NULL,
             token TEXT NOT NULL CHECK(length(token)=32 AND token NOT GLOB '*[^0-9a-f]*'),
             PRIMARY KEY (entry_id,position),
             UNIQUE (entry_id,token),
             FOREIGN KEY (entry_id,position) REFERENCES files(entry_id,position) ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

pub fn valid_article_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Only inline Markdown image destinations from a parsed image event can
/// resolve to an article's attachments. Never interpret a path or remote URL.
pub fn article_image_token<'a>(raw: &'a str, dest_url: &str) -> Option<&'a str> {
    let token = dest_url.strip_prefix("stash-image:")?;
    if !valid_article_token(token) || !raw.starts_with("![") || raw.contains(['\n', '\r']) {
        return None;
    }
    let raw = raw.strip_suffix(')')?;
    if !raw.strip_suffix(dest_url)?.ends_with("](") {
        return None;
    }
    Some(&raw[raw.len() - token.len()..])
}

impl Store {
    pub fn article_images(&self, id: i64) -> Result<Vec<(usize, String)>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT position,token FROM article_images WHERE entry_id=? ORDER BY position",
        )?;
        let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

pub(super) fn save(tx: &Transaction<'_>, id: i64, images: &[(usize, String)]) -> Result<()> {
    if !images.is_empty() {
        let mut stmt =
            tx.prepare_cached("INSERT INTO article_images(entry_id,position,token) VALUES(?,?,?)")?;
        for (position, token) in images {
            stmt.execute((id, position, token))?;
        }
    }
    Ok(())
}

/// Only rewrite actual inline Markdown images. Keep code, escaped syntax,
/// ordinary links, alt text and even examples of the token format verbatim.
pub(super) fn markers(body: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    crate::markup::parse(body)
        .into_offset_iter()
        .filter_map(move |(event, span)| {
            let Event::Start(Tag::Image { dest_url, .. }) = event else {
                return None;
            };
            let token = article_image_token(&body[span.clone()], &dest_url)?;
            let end = span.end - 1;
            Some((end - dest_url.len()..end, token))
        })
}

#[cfg(test)]
mod tests;
