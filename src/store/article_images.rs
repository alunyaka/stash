//! Markdown points to local images and files by opaque, entry-scoped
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
    raw_token(raw, dest_url, "stash-image:", true)
}

fn raw_token<'a>(raw: &'a str, url: &str, scheme: &str, image: bool) -> Option<&'a str> {
    let token = url.strip_prefix(scheme)?;
    if !valid_article_token(token)
        || !raw.starts_with(if image { "![" } else { "[" })
        || raw.contains(['\n', '\r'])
    {
        return None;
    }
    let raw = raw.strip_suffix(')')?;
    if !raw.strip_suffix(url)?.ends_with("](") {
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

/// Use the Markdown parser's original span to exclude code, links with a
/// title, reference definitions, and lookalike destinations. The browser
/// importer's stricter image-only validation stays independent.
fn attachment_token<'a>(raw: &'a str, event: &Event<'_>) -> Option<&'a str> {
    let (image, url) = match event {
        Event::Start(Tag::Image {
            dest_url,
            link_type: pulldown_cmark::LinkType::Inline,
            ..
        }) => (true, dest_url),
        Event::Start(Tag::Link {
            dest_url,
            link_type: pulldown_cmark::LinkType::Inline,
            ..
        }) => (false, dest_url),
        _ => return None,
    };
    if image && url.starts_with("stash-image:") {
        return article_image_token(raw, url);
    }
    raw_token(raw, url, "stash-file:", image)
}

/// Only a block on its own line can become an attachment card.
pub fn attachment_marker<'a>(
    body: &'a str,
    event: &Event<'_>,
    span: &Range<usize>,
) -> Option<&'a str> {
    let token = attachment_token(&body[span.clone()], event)?;
    let before = body[..span.start].trim_end_matches([' ', '\t']);
    let after = body[span.end..].trim_start_matches([' ', '\t', '\r']);
    ((before.is_empty() || before.ends_with('\n')) && (after.is_empty() || after.starts_with('\n')))
        .then_some(token)
}

pub fn inline_attachments(body: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    // The reader only replaces markers in ordinary paragraphs. In particular,
    // leave examples in code, block quotes and multiline emphasis editable.
    let mut depth = 0usize;
    let mut paragraph = false;
    crate::markup::parse(body)
        .into_offset_iter()
        .filter_map(move |(event, span)| {
            let plain = paragraph && depth == 1;
            match &event {
                Event::Start(tag) => {
                    if depth == 0 {
                        paragraph = matches!(tag, Tag::Paragraph);
                    }
                    depth += 1;
                }
                Event::End(_) => depth -= 1,
                _ => return None,
            }
            if !plain {
                return None;
            }
            let token = attachment_marker(body, &event, &span)?;
            Some((span, token))
        })
}

/// Rewrite only the destination, preserving original labels and escaping.
pub(super) fn markers(body: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    crate::markup::parse(body)
        .into_offset_iter()
        .filter_map(move |(event, span)| {
            let token = attachment_token(&body[span.clone()], &event)?;
            let end = span.end - 1;
            let dest = body[span.start..end].rsplit_once("](")?.1;
            Some((end - dest.len()..end, token))
        })
}

#[cfg(test)]
mod tests;
