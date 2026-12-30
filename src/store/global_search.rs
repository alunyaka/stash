//! Search the active library without holding the UI's SQLite connection or
//! retaining note bodies. Attachments are scanned *after* releasing SQLite.
mod choices;
mod collections;
mod query;
mod sources;
use super::{
    file_format, is_image,
    links::{Links, Target},
    tasks, Attachment, Store, TextReader, TextRequest,
};
use anyhow::Result;
pub use choices::{source_choices, SourceChoices};
use chrono::{DateTime, Local, NaiveDateTime};
pub(super) use collections::init;
pub use collections::{Collection, SavedSearches, NAME_LIMIT};
use query::Query;
pub use query::QUERY_LIMIT;
use rusqlite::{Connection, OpenFlags};
pub(super) use sources::{register_sources, split_sources};
pub use sources::{site_host, source_ranges, uses_sources, with_source_filter};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug)]
pub struct Hit {
    pub target: Target,
    pub detail: String,
    /// One-based line number in the decoded file, independent of wrapping.
    pub line: Option<usize>,
}

pub enum Update {
    Initial { hits: Vec<Hit>, files: usize },
    Scanned { hit: Option<Hit>, unreadable: bool },
}

fn excerpt(text: &str, at: usize) -> String {
    let from = at.saturating_sub(36);
    let mut chars = text.chars().skip(from);
    let mut detail = if from == 0 {
        String::new()
    } else {
        "…".into()
    };
    detail.extend(
        chars
            .by_ref()
            .take(156)
            .map(|c| if c.is_control() { ' ' } else { c }),
    );
    if chars.next().is_some() {
        detail.push('…');
    }
    detail
}

/// Return the position of the earliest of the still-missing terms and remove
/// all terms found in this field/page. Phrases must be contiguous, individual
/// terms can be spread across a title, tags, and the rest of the same object.
fn consume(text: &str, missing: &mut Vec<&str>) -> Option<usize> {
    if missing.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    let mut first = usize::MAX;
    missing.retain(|term| {
        if let Some(at) = lower.find(term) {
            first = first.min(at);
            false
        } else {
            true
        }
    });
    if first == usize::MAX {
        return None;
    }
    // A lowercase letter can have a different UTF-8 length or even expand.
    let mut bytes = 0;
    Some(
        text.chars()
            .take_while(|c| {
                bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
                bytes <= first
            })
            .count(),
    )
}

struct Pending<'a> {
    file: Attachment,
    target: Target,
    missing: Vec<&'a str>,
}

impl Pending<'_> {
    fn scan(mut self, cancel: &AtomicBool) -> Result<Option<Hit>> {
        let mut reader = TextReader::open(&self.file)?;
        let overlap = self
            .missing
            .iter()
            .map(|s| s.chars().count())
            .max()
            .unwrap_or(1)
            + 36;
        let mut text = String::new();
        let mut cursor = 0;
        let mut line = 1;
        let mut hit = None;
        while cursor < self.file.size && !cancel.load(Ordering::Relaxed) {
            let page = reader.read(TextRequest::Next(cursor))?;
            cursor = page.end;
            if page.text.contains('\r') {
                text.push_str(&page.text.replace("\r\n", "\n").replace('\r', "\n"));
            } else {
                text.push_str(&page.text);
            }
            if let Some(at) = consume(&text, &mut self.missing) {
                hit.get_or_insert_with(|| Hit {
                    target: self.target,
                    detail: excerpt(&text, at),
                    line: Some(line + text.chars().take(at).filter(|c| *c == '\n').count()),
                });
                if self.missing.is_empty() {
                    return Ok(hit);
                }
            }
            // Carry enough decoded text across a page boundary to find a
            // split phrase, even in a multi-gigabyte file without newlines.
            if let Some((cut, _)) = text.char_indices().rev().nth(overlap) {
                line += text[..cut].matches('\n').count();
                text.drain(..cut);
            }
        }
        Ok(None)
    }
}

/// Call on a worker thread. Dropping the receiver and setting cancel stops
/// the search even while it is scanning a single very large attachment.
pub fn run(
    root: &Path,
    links: &Links,
    raw: &str,
    now: NaiveDateTime,
    cancel: &AtomicBool,
    mut send: impl FnMut(Update) -> bool,
) -> Result<()> {
    let q = Query::parse(raw, now.date())?;
    let store = Store {
        db: Connection::open_with_flags(
            root.join("stash.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?,
        attachments: root.join("attachments"),
    };
    // Keep source matches and the object positions they refer to in the same
    // SQLite snapshot, even during concurrent attachment edits or cleanup.
    let snapshot = (!q.sources.is_empty())
        .then(|| store.db.unchecked_transaction())
        .transpose()?;
    let sources = q.sources.matches(&store.db, cancel)?;
    let mut hits = Vec::new();
    let mut pending = Vec::new();
    let mut stmt = store.db.prepare(
        "SELECT e.id,e.created_at,e.starred,e.folder,e.syntax,e.manual_tag_count,
                c.body,c.tags,coalesce(c.snippet_title,'')
         FROM entries e JOIN content c ON c.rowid=e.id
         WHERE e.id NOT IN (SELECT entry_id FROM shelves)
           AND (NOT ?1 OR EXISTS(SELECT 1 FROM note_pins p WHERE p.entry_id=e.id
                AND (?2 IS NULL OR p.scope=?2)))
         ORDER BY e.id DESC",
    )?;
    // With a single tag, match its local pins. Otherwise list all pinned notes.
    let scope = match q.tags.as_slice() {
        [one] => Some(one.as_str()),
        _ => None,
    };
    let mut rows = stmt.query((q.pinned, scope))?;
    while let Some(row) = rows.next()? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        if q.starred && !row.get::<_, bool>(2)? {
            continue;
        }
        if q.after.is_some() || q.before.is_some() {
            let Some(date) = DateTime::from_timestamp(row.get(1)?, 0)
                .map(|t| t.with_timezone(&Local).date_naive())
            else {
                continue;
            };
            if q.after.is_some_and(|d| date < d) || q.before.is_some_and(|d| date >= d) {
                continue;
            }
        }
        let id = row.get(0)?;
        let source = if let Some(matches) = &sources {
            let Some(found) = matches.get(&id) else {
                continue;
            };
            Some(found)
        } else {
            None
        };
        let tags: Vec<_> = row
            .get_ref(7)?
            .as_str()?
            .lines()
            .map(str::to_owned)
            .collect();
        let matching_tags = q.matches_tags(&tags, false);
        let syntax: Option<String> = row.get(4)?;
        let body = row.get_ref(6)?.as_str()?;
        let accepts = |target, name: &str| {
            q.matches_kind(target, Some(name))
                && links.get(target).is_some()
                && (!q.broken || links.unresolved(target))
        };
        let terms = |labels: &[String]| {
            let mut terms: Vec<_> = q.terms.iter().map(String::as_str).collect();
            for label in labels {
                consume(label, &mut terms);
            }
            terms
        };
        if syntax.is_none()
            && source.is_none_or(|m| m.capture.is_some())
            && q.matches_kind(Target::Task(id, 0), None)
        {
            let manual = row
                .get::<_, Option<usize>>(5)?
                .unwrap_or(tags.len())
                .min(tags.len());
            let main = tasks::primary_marker(body, tags.iter().any(|s| tasks::builtin(s)));
            for task in tasks::parse(id, body, &tags[..manual]) {
                let target = Target::Task(id, task.marker);
                let parent = main == Some(task.marker);
                if !super::embedded::scheduled(&task, parent) {
                    continue;
                }
                if (q.pinned && !parent) || !accepts(target, "") || !q.matches_task(&task, now) {
                    continue;
                }
                let mut labels = task.tags;
                labels.extend(task.inherited_tags);
                if parent {
                    labels.extend_from_slice(links.inherited_tags(id));
                }
                if !q.matches_tags(&labels, true) {
                    continue;
                }
                let mut missing = terms(&labels);
                consume(&task.title, &mut missing);
                let at = if parent {
                    consume(body, &mut missing)
                } else {
                    None
                };
                if missing.is_empty() {
                    hits.push(Hit {
                        target,
                        detail: at.map(|i| excerpt(body, i)).unwrap_or_else(|| {
                            source.map_or_else(String::new, sources::Matched::detail)
                        }),
                        line: None,
                    });
                }
            }
        }
        let target = if syntax.is_some() {
            Target::Snippet(id)
        } else {
            Target::Note(id)
        };
        if matching_tags
            && accepts(target, "")
            && syntax.as_deref().is_none_or(|lang| q.matches_lang(lang))
        {
            let mut missing = terms(&tags);
            consume(row.get_ref(8)?.as_str()?, &mut missing);
            let at = consume(body, &mut missing);
            if missing.is_empty() {
                let detail = match (at, source) {
                    (Some(i), _) => excerpt(body, i),
                    (None, Some(m)) => m.detail(),
                    (None, None) => excerpt(body.lines().nth(1).unwrap_or_default(), 0),
                };
                hits.push(Hit {
                    target,
                    detail,
                    line: None,
                });
            }
        }
        let Some(folder) = row.get::<_, Option<String>>(3)? else {
            continue;
        };
        if source.is_some_and(|m| m.files.is_empty()) || !q.matches_kind(Target::File(id, 0), None)
        {
            continue;
        }
        // A sibling can share all the same parent tags and have different
        // labels of its own. Filter each file independently before scanning.
        let labels = if q.tags.is_empty() && !q.untagged && q.terms.is_empty() {
            Vec::new()
        } else {
            super::file_tags::for_entry(&store.db, id)?
        };
        if !matching_tags && labels.is_empty() {
            continue;
        }
        let mut ocr = None;
        let mut inherited = tags;
        let parent_len = inherited.len();
        for (index, file) in store.read_files(id, Some(&folder))?.into_iter().enumerate() {
            if source.is_some_and(|m| m.files.binary_search(&index).is_err()) {
                continue;
            }
            let target = Target::File(id, index);
            if !accepts(target, &file.name) || !q.matches_filename(&file.name) {
                continue;
            }
            inherited.truncate(parent_len);
            if let Ok(i) = labels.binary_search_by_key(&index, |(pos, _)| *pos) {
                inherited.extend(labels[i].1.lines().map(str::to_owned));
                if !q.matches_tags(&inherited, false) {
                    continue;
                }
            } else if !matching_tags {
                continue;
            }
            let mut missing = terms(&inherited);
            consume(&file.name, &mut missing);
            if missing.is_empty() {
                hits.push(Hit {
                    target,
                    detail: source.map_or_else(String::new, |_| sources::FILE_DETAIL.to_owned()),
                    line: None,
                });
            } else if is_image(&file.name) {
                if ocr.is_none() {
                    ocr = Some(store.ocr_results(id)?);
                }
                if let Some(Ok(text)) = ocr.as_ref().and_then(|map| map.get(&index)) {
                    if let Some(at) = consume(text, &mut missing) {
                        if missing.is_empty() {
                            hits.push(Hit {
                                target,
                                detail: excerpt(text, at),
                                line: None,
                            });
                        }
                    }
                }
            } else {
                pending.push(Pending {
                    file,
                    target,
                    missing,
                });
            }
        }
    }
    drop(rows);
    drop(stmt);
    drop(snapshot);
    drop(store);
    if !send(Update::Initial {
        hits,
        files: pending.len(),
    }) {
        return Ok(());
    }
    for file in pending {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let result = file.scan(cancel);
        if !send(Update::Scanned {
            unreadable: result.is_err(),
            hit: result.unwrap_or_default(),
        }) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
