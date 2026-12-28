//! Wiki links refer to objects in the active library. Keep the text readable
//! and the original Markdown and all attachment bytes intact.
mod bindings;
mod bookmarks;
pub mod source;
mod visits;
pub(super) use bindings::{init, move_files, move_tasks};

use super::{tasks, Store};
use anyhow::Result;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

/// File positions and task markers refer to the current snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Target {
    Note(i64),
    Snippet(i64),
    Task(i64, usize),
    File(i64, usize),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub target: Target,
    pub title: String,
    /// Unambiguous text to insert between the brackets.
    pub label: String,
    pub context: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Anchor {
    #[default]
    Top,
    Heading(String),
    Line(usize),
}

#[derive(Default, Debug)]
pub struct Links {
    items: Vec<Item>,
    positions: HashMap<Target, usize>,
    names: HashMap<String, Target>,
    manual: HashSet<(Target, Target)>,
    missing: HashMap<Target, Vec<String>>,
    reserved: HashSet<String>,
    excerpts: HashMap<(Target, String), String>,
    previews: HashMap<Target, String>,
    headings: HashMap<Target, Vec<String>>,
    sentences: HashMap<(Target, Target), String>,
    from: HashMap<Target, Vec<Target>>,
    to: HashMap<Target, Vec<Target>>,
}

impl Links {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn get(&self, t: Target) -> Option<&Item> {
        self.positions.get(&t).map(|i| &self.items[*i])
    }

    pub fn resolve(&self, label: &str) -> Option<&Item> {
        self.destination(label).map(|(item, _)| item)
    }

    /// Literal names win. Keep a saved anchored spelling bound to its original
    /// node when the base name is later changed or reused by a different item.
    pub fn destination(&self, label: &str) -> Option<(&Item, Anchor)> {
        let name = key(label);
        let exact = self.names.get(&name).and_then(|t| self.get(*t));
        if self.reserved.contains(&name) && exact.is_none() {
            return None;
        }
        if let Some(item) = exact {
            if key(&item.label) == name || key(&item.title) == name {
                return Some((item, Anchor::Top));
            }
        }
        let base = |prefix: &str| {
            exact.or_else(|| self.names.get(&key(prefix)).and_then(|t| self.get(*t)))
        };
        if let Some((prefix, heading)) = label.rsplit_once('#') {
            if let Some(item) = base(prefix).filter(|i| matches!(i.target, Target::Note(_))) {
                if !heading.trim().is_empty() {
                    return Some((item, Anchor::Heading(heading.trim().to_owned())));
                }
            }
        }
        if let Some((prefix, number)) = label.rsplit_once(':') {
            if let Some(item) = base(prefix).filter(|i| matches!(i.target, Target::File(..))) {
                if let Ok(line @ 1..) = number.trim().parse::<usize>() {
                    return Some((item, Anchor::Line(line)));
                }
            }
        }
        exact.map(|i| (i, Anchor::Top))
    }

    pub fn unresolved(&self, source: Target) -> bool {
        self.missing.contains_key(&source)
    }

    pub fn missing(&self, source: Target) -> &[String] {
        self.missing.get(&source).map_or(&[], Vec::as_slice)
    }

    pub fn can_create(&self, label: &str) -> bool {
        let label = label.trim();
        !label.is_empty()
            && label.chars().count() <= 128
            && !crate::tags::inline(label)
                .iter()
                .any(|tag| crate::snippets::is_snippet(tag))
            && !label.contains(['\n', '\r', '[', ']', '|'])
            && heading(&format!("# {label}")) == label
            && !self.reserved.contains(&key(label))
            && self.resolve(label).is_none()
    }

    pub fn excerpt(&self, source: Target, dest: Target) -> Option<&str> {
        self.sentences.get(&(source, dest)).map(String::as_str)
    }

    pub fn headings(&self, t: Target) -> &[String] {
        self.headings.get(&t).map_or(&[], Vec::as_slice)
    }
    pub fn preview(&self, t: Target) -> Option<&str> {
        self.previews.get(&t).map(String::as_str)
    }

    fn remember(&mut self, source: Target, body: &str, offset: usize, label: &str) {
        let before = &body[..offset];
        let start = before
            .rfind(['\n', '!', '?', '.'])
            .map_or(0, |i| i + 1)
            .max(before.char_indices().rev().nth(92).map_or(0, |(i, _)| i));
        let mut text = body[start..]
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .chars()
            .take(225)
            .collect::<String>();
        if let Some(i) = text.find(". ") {
            text.truncate(i + 1);
        }
        self.excerpts.entry((source, key(label))).or_insert(text);
    }

    pub fn has_links(&self, target: Target) -> bool {
        self.from.contains_key(&target) || self.to.contains_key(&target)
    }

    pub fn manual(&self, source: Target, destination: Target) -> bool {
        self.manual.contains(&(source, destination))
    }

    pub fn backlinks(&self, t: Target) -> Vec<&Item> {
        self.to
            .get(&t)
            .into_iter()
            .flatten()
            .filter_map(|s| self.get(*s))
            .collect()
    }

    pub fn outgoing(&self, t: Target) -> Vec<&Item> {
        self.from
            .get(&t)
            .into_iter()
            .flatten()
            .filter_map(|s| self.get(*s))
            .collect()
    }
}

fn key(label: &str) -> String {
    label.trim().to_lowercase()
}

/// Byte ranges include both pairs of brackets. A Markdown display alias
/// ([[target|display]]) does not affect the destination.
pub fn spans(text: &str) -> Vec<(Range<usize>, &str)> {
    if !text.contains("[[") {
        return Vec::new();
    }
    let options =
        Options::ENABLE_WIKILINKS | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    Parser::new_ext(text, options)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            let Event::Start(Tag::Link {
                link_type: LinkType::WikiLink { .. },
                ..
            }) = event
            else {
                return None;
            };
            let inner = text[range.clone()].strip_prefix("[[")?.strip_suffix("]]")?;
            let label = inner.split('|').next()?.trim();
            (!label.is_empty() && !inner.contains(['\n', '\r'])).then_some((range, label))
        })
        .collect()
}

/// A real code snippet is not Markdown. Permit explicit links (including
/// indented comments), but leave identifiers indexed as array[[index]] alone.
fn snippet_labels(code: &str) -> impl Iterator<Item = &str> {
    code.match_indices("[[").filter_map(|(i, _)| {
        if code[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || "_])\\!".contains(c))
        {
            return None;
        }
        let rest = &code[i + 2..];
        let end = rest.find(['[', ']', '\r', '\n'])?;
        let label = rest[..end].split('|').next()?.trim();
        (!label.is_empty() && rest[end..].starts_with("]]")).then_some(label)
    })
}

fn short(text: &str) -> String {
    text.trim()
        .chars()
        .take(128)
        .map(|c| match c {
            '[' => '［',
            ']' => '］',
            '|' => '｜',
            '\\' => '＼',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn heading(body: &str) -> String {
    let line = body.trim_start().lines().next().unwrap_or_default();
    let line = &line[..line.floor_char_boundary(4096)];
    let mut title = String::new();
    let mut quoted = false;
    for event in Parser::new_ext(
        line,
        Options::ENABLE_WIKILINKS | Options::ENABLE_STRIKETHROUGH,
    ) {
        // A new note or task containing only [[Title]] must not itself
        // become a second "Title" and make its own reference ambiguous.
        match event {
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::Html(s) => {
                title.push_str(&s)
            }
            Event::Start(Tag::Link {
                link_type: LinkType::WikiLink { .. },
                ..
            }) => {
                quoted = true;
                title.push('«');
            }
            Event::End(pulldown_cmark::TagEnd::Link) if quoted => {
                quoted = false;
                title.push('»');
            }
            _ => {}
        }
    }
    let mut clean = title.trim();
    while let Some((rest, word)) = clean.rsplit_once(char::is_whitespace) {
        if !word.starts_with('#') || crate::tags::inline(word).is_empty() {
            break;
        }
        clean = rest.trim_end();
    }
    short(if clean.is_empty() { line } else { clean })
}

impl Target {
    fn qualifier(self) -> String {
        match self {
            Self::Note(id) => format!("Заметка {id}"),
            Self::Snippet(id) => format!("Сниппет {id}"),
            Self::Task(id, m) => format!("Задача {id}.{m}"),
            Self::File(id, p) => format!("Файл {id}.{}", p + 1),
        }
    }
}

impl Links {
    fn add(&mut self, target: Target, title: String, context: String) {
        let title = if title.is_empty() {
            target.qualifier()
        } else {
            title
        };
        self.positions.insert(target, self.items.len());
        self.items.push(Item {
            target,
            title,
            label: String::new(),
            context,
        });
    }

    fn collect(&mut self, tx: &rusqlite::Transaction<'_>) -> Result<Vec<(Target, String)>> {
        // Never load attachment data or indexed file contents into the links list.
        let mut refs = Vec::new();
        let mut stmt = tx.prepare(
            "SELECT e.id,e.syntax IS NOT NULL,c.body,coalesce(c.snippet_title,''),c.tags
             FROM content c JOIN entries e ON e.id=c.rowid
             WHERE e.id NOT IN (SELECT entry_id FROM shelves) ORDER BY c.rowid DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let body = row.get_ref(2)?.as_str()?;
            let context = row
                .get_ref(4)?
                .as_str()?
                .lines()
                .next()
                .map(|s| format!("#{}", short(s)))
                .unwrap_or_else(|| format!("№{id}"));
            if row.get::<_, bool>(1)? {
                let t = Target::Snippet(id);
                let name = row.get_ref(3)?.as_str()?;
                let title = if name.is_empty() {
                    body.trim_start().lines().next().unwrap_or_default()
                } else {
                    name
                };
                self.add(t, short(title), context);
                self.previews.insert(t, body.chars().take(360).collect());
                for label in snippet_labels(body) {
                    if let Some(offset) = body.find(&format!("[[{label}")) {
                        self.remember(t, body, offset, label);
                    }
                    refs.push((t, label.to_owned()));
                }
                continue;
            }
            let note = tasks::is_note(body).then_some(Target::Note(id));
            if let Some(t) = note {
                self.add(t, heading(body), context);
                if body.contains(['#', '-', '=']) {
                    let titles = crate::markup::outline(body)
                        .into_iter()
                        .map(|section| section.title)
                        .filter(|s| {
                            !s.trim().is_empty() && !s.contains(['[', ']', '|', '\n', '\r'])
                        })
                        .collect::<Vec<_>>();
                    if !titles.is_empty() {
                        self.headings.insert(t, titles);
                    }
                }
                self.previews
                    .insert(t, body.trim_start().chars().take(360).collect());
            }
            let mut ranges = Vec::new();
            if body.contains("[ ]") || body.contains("[X]") || body.contains("[x]") {
                for task in tasks::parse(id, body, &[]) {
                    let t = Target::Task(id, task.marker);
                    let mut detail = if let Some(parent) = self.get(Target::Note(id)) {
                        parent.title.clone()
                    } else if let Some(tag) = task.tags.first() {
                        format!("#{}", short(tag))
                    } else {
                        String::new()
                    };
                    if task.done || task.due.is_some() {
                        if !detail.is_empty() {
                            detail.push_str(" · ");
                        }
                        if task.done {
                            detail.push_str("Завершена");
                        } else if let Some(day) = task.due {
                            detail.push_str(&day.format("%d.%m.%Y").to_string());
                        }
                    }
                    self.previews
                        .insert(t, task.title.chars().take(360).collect());
                    self.add(t, heading(&task.title), detail);
                    ranges.push((task.marker..task.marker + task.source.len(), t));
                }
            }
            // Mentions on checkbox lines belong to that task, not its parent.
            for (range, label) in spans(body) {
                let i = ranges.partition_point(|(r, _)| r.end <= range.start);
                let source = ranges
                    .get(i)
                    .filter(|(r, _)| r.contains(&range.start))
                    .map(|(_, t)| *t)
                    .or(note);
                if let Some(t) = source {
                    self.remember(t, body, range.start, label);
                    refs.push((t, label.to_owned()));
                }
            }
        }
        let mut stmt = tx.prepare(
            "SELECT entry_id,position,name,size FROM files WHERE entry_id NOT IN
              (SELECT entry_id FROM shelves) ORDER BY entry_id DESC,position",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let context = self
                .get(Target::Note(id))
                .or_else(|| self.get(Target::Snippet(id)))
                .map(|item| item.title.clone())
                .unwrap_or_else(|| format!("№{id}"));
            let target = Target::File(id, row.get(1)?);
            self.previews.insert(
                target,
                format!("{} байт  ·  {}", row.get::<_, u64>(3)?, context),
            );
            self.add(target, short(row.get_ref(2)?.as_str()?), context);
        }
        Ok(refs)
    }

    fn name_items(&mut self, mut bound: HashMap<String, Option<Target>>) {
        // If a spelling was already in use, the original reference wins over
        // a new namesake. Otherwise ambiguous plain names stay unresolved.
        let mut counts = HashMap::new();
        for item in &self.items {
            *counts.entry(key(&item.title)).or_insert(0) += 1;
        }
        for item in &mut self.items {
            let name = key(&item.title);
            if bound
                .get(&name)
                .map_or(counts[&name] == 1, |t| *t == Some(item.target))
            {
                item.label.clone_from(&item.title);
            } else {
                item.label = format!("{} · {}", item.title, item.target.qualifier());
                while counts.contains_key(&key(&item.label))
                    || bound
                        .get(&key(&item.label))
                        .is_some_and(|t| *t != Some(item.target))
                {
                    item.label.push('·');
                }
            }
            bound.insert(key(&item.label), Some(item.target));
        }
        self.reserved = counts.into_keys().chain(bound.keys().cloned()).collect();
        self.names = bound
            .into_iter()
            .filter_map(|(label, t)| Some((label, t?)))
            .collect();
    }

    fn connect(&mut self, tx: &rusqlite::Transaction<'_>, refs: &[(Target, String)]) -> Result<()> {
        let nodes = bindings::nodes(tx)?;
        let mut bindings = HashMap::new();
        let mut saved = HashSet::new();
        let labels: HashSet<_> = refs
            .iter()
            .map(|(t, label)| (t.entry(), key(label)))
            .collect();
        let mut stale = Vec::new();
        let mut stmt = tx.prepare(
            "SELECT source,name,node,source IN (SELECT entry_id FROM shelves) FROM wiki_names",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let source = row.get(0)?;
            let name: String = row.get(1)?;
            if !row.get::<_, bool>(3)? && !labels.contains(&(source, name.clone())) {
                stale.push((source, name));
                continue;
            }
            let node: Option<i64> = row.get(2)?;
            bindings.insert(name.clone(), node.and_then(|n| nodes.get(&n).copied()));
            saved.insert((source, name));
        }
        for pair in stale {
            tx.execute("DELETE FROM wiki_names WHERE source=? AND name=?", pair)?;
        }
        self.name_items(bindings);

        let mut edges = HashSet::new();
        for (source, label) in refs {
            let name = &key(label);
            let destination = self
                .destination(label)
                .map(|(item, anchor)| (item.target, anchor));
            let bad_heading=destination.as_ref().is_some_and(|(dest,a)|{
                matches!(a, Anchor::Heading(h) if !self.headings(*dest).iter().any(|s|key(s)==key(h)))
            });
            if destination.is_none() || bad_heading {
                let list = self.missing.entry(*source).or_default();
                if !list.contains(label) {
                    list.push(label.clone());
                }
            }
            let Some((dest, _)) = destination else {
                continue;
            };
            if *source == dest {
                continue;
            }
            if saved.insert((source.entry(), name.clone())) {
                tx.prepare_cached("INSERT INTO wiki_names(source,name,node) VALUES(?,?,?)")?
                    .execute((source.entry(), name, dest.node(tx)?))?;
            }
            if edges.insert((*source, dest)) {
                if let Some(text) = self.excerpts.remove(&(*source, name.clone())) {
                    self.sentences.insert((*source, dest), text);
                }
                self.connect_pair(*source, dest);
            }
        }
        self.excerpts = HashMap::new();
        let mut stmt = tx.prepare("SELECT source,destination FROM wiki_edges ORDER BY rowid")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (Some(&source), Some(&dest)) = (
                nodes.get(&row.get::<_, i64>(0)?),
                nodes.get(&row.get::<_, i64>(1)?),
            ) else {
                continue;
            };
            if self.get(source).is_some() && self.get(dest).is_some() {
                self.manual.insert((source, dest));
                if edges.insert((source, dest)) {
                    self.connect_pair(source, dest);
                }
            }
        }
        Ok(())
    }

    fn connect_pair(&mut self, source: Target, dest: Target) {
        self.from.entry(source).or_default().push(dest);
        self.to.entry(dest).or_default().push(source);
    }
}

impl Store {
    pub fn set_link(&self, source: Target, destination: Target, active: bool) -> Result<()> {
        bindings::set_link(&self.db, source, destination, active)
    }

    /// Rebuild the in-memory snapshot after a change. Persist only first-use
    /// bindings and removed references, never process files or rewrite text.
    pub fn links(&self) -> Result<Links> {
        let tx = self.db.unchecked_transaction()?;
        let mut links = Links::default();
        let refs = links.collect(&tx)?;
        links.connect(&tx, &refs)?;
        tx.commit()?;
        Ok(links)
    }
}

#[cfg(test)]
mod tests;
