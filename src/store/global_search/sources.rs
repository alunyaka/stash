//! Explicit source filters. Ordinary searches never read either metadata table.
//! The library worker and the section filters use the same bound SQL predicates.
use anyhow::{ensure, Context, Result};
use rusqlite::{functions::FunctionFlags, params_from_iter, types::Value, Connection};
use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Site,
    App,
    Source,
    Has,
}

impl Key {
    fn parse(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("site") {
            Some(Self::Site)
        } else if name.eq_ignore_ascii_case("app") {
            Some(Self::App)
        } else if name.eq_ignore_ascii_case("source") {
            Some(Self::Source)
        } else if name.eq_ignore_ascii_case("has") {
            Some(Self::Has)
        } else {
            None
        }
    }
}

struct Term<'a> {
    range: Range<usize>,
    key: Key,
    value: &'a str,
}

// Keep the original byte offsets for the local tag editor and the picker.
// A quoted operator is plain text. A quoted *value* can include spaces, tags,
// and Windows backslashes. While typing, the last quote may still be open.
fn terms(raw: &str) -> impl Iterator<Item = Term<'_>> {
    let mut rest = if raw.contains(':') { raw } else { "" };
    std::iter::from_fn(move || {
        while !rest.is_empty() {
            rest = rest.trim_start();
            if let Some(quoted) = rest.strip_prefix('"') {
                rest = quoted.split_once('"').map_or("", |(_, tail)| tail);
                continue;
            }
            let start = raw.len() - rest.len();
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '"')
                .unwrap_or(rest.len());
            let (word, tail) = rest.split_at(end);
            rest = tail;
            let Some((name, mut value)) = word.split_once(':') else {
                continue;
            };
            let Some(key) = Key::parse(name) else {
                continue;
            };
            if value.is_empty() {
                if let Some(quoted) = rest.strip_prefix('"') {
                    (value, rest) = quoted.split_once('"').unwrap_or((quoted, ""));
                }
            }
            if key == Key::Has && !value.eq_ignore_ascii_case("source") {
                continue;
            }
            return Some(Term {
                range: start..raw.len() - rest.len(),
                key,
                value,
            });
        }
        None
    })
}

/// Includes incomplete filters so their arguments never leak to search history.
pub fn uses_sources(raw: &str) -> bool {
    terms(raw).next().is_some()
}

pub fn source_ranges(raw: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    terms(raw).map(|term| term.range)
}

fn without(raw: &str, ranges: impl Iterator<Item = Range<usize>>) -> Cow<'_, str> {
    let mut result = String::new();
    let mut end = 0;
    let mut append = |piece: &str| {
        let piece = piece.trim();
        if !piece.is_empty() {
            if !result.is_empty() {
                result.push(' ');
            }
            result.push_str(piece);
        }
    };
    for range in ranges {
        append(&raw[end..range.start]);
        end = range.end;
    }
    if end == 0 {
        return Cow::Borrowed(raw);
    }
    append(&raw[end..]);
    Cow::Owned(result)
}

/// Replace one key, or clear all specific filters for “any source”.
/// Preserve literal quoted text and unrelated search conditions.
pub fn with_source_filter(raw: &str, key: &str, value: &str) -> String {
    let Some(wanted) = Key::parse(key) else {
        return raw.to_owned();
    };
    let value = value.trim();
    if value.contains('"')
        || value.contains(char::is_control)
        || (wanted == Key::Has && !value.is_empty() && !value.eq_ignore_ascii_case("source"))
    {
        return raw.to_owned();
    }
    let any = wanted == Key::Has && !value.is_empty();
    let rest = without(
        raw,
        terms(raw)
            .filter(|t| any || t.key == wanted)
            .map(|t| t.range),
    );
    let mut result = rest.trim().to_owned();
    if !value.is_empty() {
        // The user may still be typing a phrase. Keep the picker value
        // outside that phrase so it never enters ordinary search history.
        if result.matches('"').count() % 2 == 1 {
            result.push('"');
        }
        if !result.is_empty() {
            result.push(' ');
        }
        result.push_str(key);
        result.push(':');
        if wanted == Key::App || value.contains(char::is_whitespace) {
            result.push('"');
            result.push_str(value);
            result.push('"');
        } else {
            result.push_str(value);
        }
    }
    result
}

/// Canonical ASCII/IDNA hostname (or IP literal) for a site filter or picker.
/// Paths, schemes, ports, and queries do not participate in site matching.
pub fn site_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.contains(['\\', '"'])
        || raw.contains(char::is_whitespace)
        || raw.contains(char::is_control)
    {
        return None;
    }
    let address = match raw.split_once("://") {
        Some((scheme, address))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            address
        }
        Some((scheme, _)) if !scheme.contains(['/', '?', '#']) => return None,
        _ => raw,
    };
    let authority = address.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') || authority.ends_with(':') {
        return None;
    }
    let url = Url::parse(&format!("https://{authority}")).ok()?;
    let host = url.host_str()?;
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.split('.').any(str::is_empty) || host.contains(['*', '%', '"']) {
        return None;
    }
    Some(host.to_owned())
}

fn stored_host(url: &str) -> Option<Cow<'_, str>> {
    let (scheme, address) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    // Stored URLs are already canonical. Avoid parsing another full URL
    // per row in the common case of an ASCII host with no explicit port.
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    if authority
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
    {
        let host = authority.strip_suffix('.').unwrap_or(authority);
        return (!host.split('.').any(str::is_empty)).then_some(Cow::Borrowed(host));
    }
    site_host(url).map(Cow::Owned)
}

pub(super) fn same_site(url: &str, wanted: &str) -> bool {
    stored_host(url).is_some_and(|host| {
        host == wanted
            || host
                .strip_suffix(wanted)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn caption(app: &str, url: &str) -> String {
    let app = app.trim();
    let app =
        (!app.is_empty() && app.len() <= 256 && !app.contains(char::is_control)).then_some(app);
    match (app, stored_host(url)) {
        (Some(app), Some(site)) => format!("{app} · {site}"),
        (Some(app), None) => app.to_owned(),
        (None, Some(site)) => site.into_owned(),
        (None, None) => "Заголовок окна".to_owned(),
    }
}

fn field<'a>(ctx: &'a rusqlite::functions::Context<'_>, index: usize) -> rusqlite::Result<&'a str> {
    ctx.get_raw(index)
        .as_str()
        .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))
}

pub(in crate::store) fn register_sources(db: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    db.create_scalar_function("stash_source_site", 2, flags, |ctx| {
        Ok(same_site(field(ctx, 0)?, field(ctx, 1)?))
    })?;
    db.create_scalar_function("stash_source_contains", -1, flags, |ctx| {
        // SQLite's built-in lower() only handles ASCII.
        let needle = field(ctx, 0)?;
        for index in 1..ctx.len() {
            if field(ctx, index)?.to_lowercase().contains(needle) {
                return Ok(true);
            }
        }
        Ok(false)
    })?;
    Ok(())
}

#[derive(Debug)]
enum Predicate {
    Site(String),
    App(String),
    Text(String),
    Any,
}

#[derive(Debug, Default)]
pub(in crate::store) struct SourceFilter(Vec<Predicate>);

pub(in crate::store) fn split_sources(raw: &str) -> Result<(Cow<'_, str>, SourceFilter)> {
    let mut filters = Vec::new();
    let mut ranges = Vec::new();
    for term in terms(raw) {
        ensure!(
            filters.len() < 32,
            "Слишком много фильтров источников. Максимум 32"
        );
        let value = term.value.trim();
        filters.push(match term.key {
            Key::Site => Predicate::Site(
                site_host(value).context("Укажите сайт, например site:example.org")?,
            ),
            Key::App => {
                ensure!(!value.is_empty(), "Укажите приложение, например app:chrome");
                Predicate::App(value.to_lowercase())
            }
            Key::Source => {
                ensure!(
                    !value.is_empty(),
                    "Укажите часть источника, например source:статья"
                );
                Predicate::Text(value.to_lowercase())
            }
            Key::Has => Predicate::Any,
        });
        ranges.push(term.range);
    }
    Ok((without(raw, ranges.into_iter()), SourceFilter(filters)))
}

pub(super) const FILE_DETAIL: &str = "Путь вложения";

#[derive(Default)]
pub(super) struct Matched {
    pub capture: Option<String>,
    pub files: Vec<usize>,
}

impl Matched {
    pub fn detail(&self) -> String {
        self.capture.as_deref().unwrap_or(FILE_DETAIL).to_owned()
    }
}

impl SourceFilter {
    pub(in crate::store) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    fn accepts_paths(&self) -> bool {
        self.0
            .iter()
            .all(|p| matches!(p, Predicate::Text(_) | Predicate::Any))
    }

    // Each branch evaluates *all* predicates on a single source, never mixing
    // sibling files. The worker also asks for a caption and matching positions.
    fn select(&self, sql: &mut String, args: &mut Vec<Value>, details: bool) {
        sql.push_str("SELECT entry_id");
        if details {
            sql.push_str(",NULL,app,url");
        }
        sql.push_str(" FROM capture_sources WHERE 1");
        for predicate in &self.0 {
            let (test, value) = match predicate {
                Predicate::Site(v) => (" AND stash_source_site(url,?)", v),
                Predicate::App(v) => (" AND stash_source_contains(?,app)", v),
                Predicate::Text(v) => (" AND stash_source_contains(?,app,title,url)", v),
                Predicate::Any => continue,
            };
            sql.push_str(test);
            args.push(value.clone().into());
        }
        if self.accepts_paths() {
            sql.push_str(" UNION ALL SELECT entry_id");
            if details {
                sql.push_str(",position,NULL,NULL");
            }
            sql.push_str(" FROM file_sources WHERE 1");
            for predicate in &self.0 {
                if let Predicate::Text(value) = predicate {
                    sql.push_str(" AND stash_source_contains(?,path)");
                    args.push(value.clone().into());
                }
            }
        }
    }

    pub(in crate::store) fn append_sql(&self, sql: &mut String, args: &mut Vec<Value>) {
        if !self.is_empty() {
            sql.push_str(" AND e.id IN (");
            self.select(sql, args, false);
            sql.push(')');
        }
    }

    /// Retain only active IDs, short captions and matching file positions.
    pub(super) fn matches(
        &self,
        db: &Connection,
        cancel: &AtomicBool,
    ) -> Result<Option<HashMap<i64, Matched>>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        register_sources(db)?;
        let mut sql = String::from("SELECT * FROM (");
        let mut args = Vec::new();
        self.select(&mut sql, &mut args, true);
        sql.push_str(") WHERE entry_id NOT IN (SELECT entry_id FROM shelves)");
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut found = HashMap::<i64, Matched>::new();
        while let Some(row) = rows.next()? {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let entry = found.entry(row.get(0)?).or_default();
            if let Some(pos) = row.get(1)? {
                entry.files.push(pos);
            } else {
                entry.capture = Some(caption(
                    row.get_ref(2)?.as_str()?,
                    row.get_ref(3)?.as_str()?,
                ));
            }
        }
        // Avoid quadratic sibling checks when one note contains many files.
        for matched in found.values_mut() {
            matched.files.sort_unstable();
        }
        Ok(Some(found))
    }
}
