//! Wiki links refer to objects in the active library. Keep the text readable
//! and the original Markdown and all attachment bytes intact.
mod bindings;
mod bookmarks;
mod index;
pub use index::LibraryIndex;
pub mod source;
mod visits;
pub(super) use bindings::{connect_snippet, init, move_files, move_tasks};

use super::{tasks, Store};
use anyhow::Result;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

/// File positions and task markers refer to the current snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Target {
    Note(i64),
    Snippet(i64),
    Task(i64, usize),
    File(i64, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

#[derive(Clone, Copy, Debug)]
pub struct TaskBlock {
    pub marker: usize,
    pub done: bool,
    pub date: Option<chrono::NaiveDate>,
    pub time: Option<chrono::NaiveTime>,
}

#[derive(Default, Debug)]
pub struct Links {
    blocks: HashMap<i64, TaskBlock>,
    // Unlike a normal wiki mention, an embedded task inherits the tags
    // of every active note that contains its block.
    task_parents: HashMap<i64, Vec<i64>>,
    inherited: HashMap<i64, Vec<String>>,
    items: Vec<Item>,
    positions: HashMap<Target, usize>,
    names: HashMap<String, Target>,
    manual: HashSet<(Target, Target)>,
    lines: HashMap<(Target, Target), usize>,
    missing: HashMap<Target, Vec<String>>,
    reserved: HashSet<String>,
    previews: HashMap<Target, Arc<str>>,
    headings: HashMap<Target, Arc<[String]>>,
    sentences: HashMap<(Target, Target), Arc<str>>,
    from: HashMap<Target, Vec<Target>>,
    to: HashMap<Target, Vec<Target>>,
}

impl Links {
    pub fn task_block(&self, id: i64) -> Option<TaskBlock> {
        self.blocks.get(&id).copied()
    }
    pub fn task_parents(&self, id: i64) -> &[i64] {
        self.task_parents.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn inherited_tags(&self, id: i64) -> &[String] {
        self.inherited.get(&id).map_or(&[], Vec::as_slice)
    }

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
                .any(|tag| crate::snippets::is_snippet(tag) || tasks::builtin(tag))
            && !label.contains(['\n', '\r', '[', ']', '|'])
            && heading(&format!("# {label}")) == label
            && !self.reserved.contains(&key(label))
            && self.resolve(label).is_none()
    }

    pub fn excerpt(&self, source: Target, dest: Target) -> Option<&str> {
        self.sentences.get(&(source, dest)).map(AsRef::as_ref)
    }

    pub fn headings(&self, t: Target) -> &[String] {
        self.headings.get(&t).map_or(&[], AsRef::as_ref)
    }
    pub fn preview(&self, t: Target) -> Option<&str> {
        self.previews.get(&t).map(AsRef::as_ref)
    }

    fn sentence(body: &str, offset: usize) -> Arc<str> {
        let before = &body[..offset];
        // Bound both scans even for one long line with many [[references]].
        let mut start = before.char_indices().rev().nth(92).map_or(0, |(i, _)| i);
        if let Some(i) = before[start..].rfind(['\n', '!', '?', '.']) {
            start += i + 1;
        }
        let mut text = body[start..]
            .trim_start()
            .chars()
            .take(225)
            .take_while(|c| *c != '\n')
            .collect::<String>();
        text.truncate(text.trim_end().len());
        if let Some(i) = text.find(". ") {
            text.truncate(i + 1);
        }
        text.into()
    }

    pub fn has_links(&self, target: Target) -> bool {
        self.from.contains_key(&target) || self.to.contains_key(&target)
    }

    pub fn source_line(&self, source: Target, destination: Target) -> Option<usize> {
        self.lines.get(&(source, destination)).copied()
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
fn snippet_labels(code: &str) -> impl Iterator<Item = (usize, &str)> {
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
        (!label.is_empty() && rest[end..].starts_with("]]")).then_some((i, label))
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
    fn name_items(&mut self, mut bound: HashMap<String, Option<Target>>) {
        // If a spelling was already in use, the original reference wins over
        // a new namesake. Otherwise ambiguous plain names stay unresolved.
        let names = self
            .items
            .iter()
            .map(|item| key(&item.title))
            .collect::<Vec<_>>();
        let mut counts = HashMap::with_capacity(names.len());
        for name in &names {
            *counts.entry(name.as_str()).or_insert(0) += 1;
        }
        bound.reserve(names.len());
        for (item, name) in self.items.iter_mut().zip(&names) {
            let label = if bound
                .get(name)
                .map_or(counts[name.as_str()] == 1, |t| *t == Some(item.target))
            {
                item.label.clone_from(&item.title);
                name.clone()
            } else {
                item.label = format!("{} · {}", item.title, item.target.qualifier());
                let mut label = key(&item.label);
                while counts.contains_key(label.as_str())
                    || bound.get(&label).is_some_and(|t| *t != Some(item.target))
                {
                    item.label.push('·');
                    label.push('·');
                }
                label
            };
            bound.insert(label, Some(item.target));
        }
        // Only unresolved spellings need reserving separately. A resolved
        // spelling is already protected by the destination lookup.
        for (name, count) in counts {
            if count > 1 && !bound.contains_key(name) {
                self.reserved.insert(name.to_owned());
            }
        }
        self.names.reserve(bound.len());
        for (label, target) in bound {
            if let Some(target) = target.filter(|t| self.positions.contains_key(t)) {
                self.names.insert(label, target);
            } else {
                self.reserved.insert(label);
            }
        }
    }

    fn connect<'a>(
        &mut self,
        tx: &rusqlite::Transaction<'_>,
        refs: impl Iterator<Item = &'a index::Mention> + Clone,
    ) -> Result<()> {
        let nodes = bindings::nodes(tx)?;
        let mut bindings = HashMap::new();
        let mut saved = HashSet::new();
        let labels: HashSet<_> = refs
            .clone()
            .map(|m| (m.source.entry(), key(&m.label)))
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
        for index::Mention {
            source,
            label,
            excerpt,
        } in refs
        {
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
                self.sentences.insert((*source, dest), excerpt.clone());
                self.connect_pair(*source, dest);
            }
        }
        let mut stmt = tx.prepare(
            "SELECT e.source,e.destination,l.line FROM wiki_edges e
            LEFT JOIN wiki_edge_lines l USING(source,destination) ORDER BY e.rowid",
        )?;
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
                if let Some(line) = row.get::<_, Option<usize>>(2)? {
                    self.lines.insert((source, dest), line);
                }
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
        let mut cache = LibraryIndex::default();
        cache.read_all(&tx)?;
        let links = cache.links(&tx)?;
        tx.commit()?;
        Ok(links)
    }
}

#[cfg(test)]
mod tests;
