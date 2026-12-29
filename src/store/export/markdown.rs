use super::{Article, Catalog, Target};
use crate::store::{
    article_images, is_image,
    links::{self, Anchor},
    tasks,
};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

/// Generated Markdown is safe to move between drives, including paths with
/// spaces or non-ASCII text. The catalog paths use '/' on every platform.
pub(super) fn url(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._/".contains(&b) {
            out.push(char::from(b));
        } else {
            write!(out, "%{b:02X}").unwrap();
        }
    }
    out
}

/// Escape generated labels only. The original Markdown and code are user
/// documents and keep their original escaping, indentation and line endings.
fn label(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if "\\[]<>!*_`|~".contains(ch) {
            out.push('\\');
        }
        out.push(if ch.is_control() { ' ' } else { ch });
    }
    out
}

fn fragment(anchor: Anchor) -> String {
    match anchor {
        Anchor::Top => String::new(),
        Anchor::Line(n) => format!("#L{n}"),
        Anchor::Heading(heading) => {
            // GitHub-style heading slugs work without inserting markup into
            // the target's heading, which may itself contain wiki links.
            let slug: String = heading
                .to_lowercase()
                .chars()
                .filter(|ch| ch.is_alphanumeric() || "_- ".contains(*ch))
                .map(|ch| if ch == ' ' { '-' } else { ch })
                .collect();
            format!("#{}", url(&slug))
        }
    }
}

fn snippet(title: &str, lang: &str, code: &str) -> String {
    // Even source containing a fenced Markdown document must stay literal.
    let mut longest = 2;
    let mut run = 0;
    for byte in code.bytes() {
        if byte == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    let lang = if crate::snippets::SYNTAXES
        .iter()
        .any(|&(key, _)| key == lang)
    {
        lang
    } else {
        ""
    };
    let mut content = format!("# {}\n\n{fence}{lang}\n{code}", label(title));
    if !code.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(&fence);
    content
}

impl Catalog<'_> {
    fn body(
        &self,
        article: &Article,
        body: &str,
        images: &[(usize, String)],
        embedded: &mut HashSet<usize>,
    ) -> String {
        if let Some(lang) = &article.syntax {
            return snippet(&article.title, lang, body);
        }
        if body.trim().is_empty() {
            return format!("# {}", label(&article.title));
        }
        let mut edits = Vec::new();
        if !images.is_empty() {
            let positions: HashMap<_, _> = images
                .iter()
                .map(|(pos, token)| (token.as_str(), *pos))
                .collect();
            for (range, token) in article_images::markers(body) {
                let Some(&pos) = positions.get(token) else {
                    continue;
                };
                if let Some(dest) = self.locations.get(&Target::File(article.id, pos)) {
                    edits.push((range, format!("../{dest}")));
                    embedded.insert(pos);
                }
            }
        }
        // Keep unresolved references literal. A same-named active object is
        // not evidence of an archived document's original destination.
        if article.section != "archive" {
            for (range, name) in links::spans(body) {
                let Some((item, anchor)) = self.links.destination(name) else {
                    continue;
                };
                let Some(dest) = self.locations.get(&item.target) else {
                    continue;
                };
                let inner = &body[range.start + 2..range.end - 2];
                let display = inner.split_once('|').map_or(name, |(_, alias)| alias);
                edits.push((
                    range,
                    format!("[{}](../{dest}{})", label(display), fragment(anchor)),
                ));
            }
            // Keep checkbox text and its metadata together in their original
            // note. Other notes and the index can address the task directly.
            for (range, _) in tasks::lines(body) {
                let line = &body[range.clone()];
                let pos = range.start
                    + tasks::metadata_range(line)
                        .map_or_else(|| line.trim_end().len(), |meta| meta.start);
                edits.push((pos..pos, format!(" <a id=\"task-{}\"></a>", range.start)));
            }
        }
        edits.sort_by_key(|(range, _)| range.start);
        let mut out = String::with_capacity(body.len());
        let mut cursor = 0;
        for (range, replacement) in edits {
            if range.start < cursor {
                continue;
            }
            out.push_str(&body[cursor..range.start]);
            out.push_str(&replacement);
            cursor = range.end;
        }
        out.push_str(&body[cursor..]);
        out
    }

    pub(super) fn markdown(
        &self,
        article: &Article,
        body: &str,
        tags: &str,
        images: &[(usize, String)],
    ) -> String {
        let mut embedded = HashSet::new();
        let mut out = self.body(article, body, images, &mut embedded);
        if article.files.len() > embedded.len() {
            out.push_str("\n\n## Вложения\n");
        }
        for (position, file) in article.files.iter().enumerate() {
            if embedded.contains(&position) {
                continue;
            }
            let path = &self.locations[&Target::File(article.id, position)];
            let prefix = if is_image(&file.name) { "!" } else { "- " };
            writeln!(out, "\n{prefix}[{}](../{path})", label(&file.name)).unwrap();
        }
        // Code is verbatim. Expose its references alongside manually created
        // edges, including any links added to a task or attachment.
        let mut show_heading = true;
        for target in &article.targets {
            for other in self.links.outgoing(*target) {
                if article.syntax.is_none() && !self.links.manual(*target, other.target) {
                    continue;
                }
                let Some(path) = self.locations.get(&other.target) else {
                    continue;
                };
                if show_heading {
                    out.push_str("\n\n## Связи\n\n");
                    show_heading = false;
                }
                let source = self
                    .links
                    .get(*target)
                    .map_or(String::new(), |i| label(&i.title));
                writeln!(out, "- {source} → [{}](../{path})", label(&other.title)).unwrap();
            }
        }
        out.push_str("\n\n---\n\n");
        if article.starred {
            out.push_str("★  ");
        }
        if let Some(timestamp) = chrono::DateTime::from_timestamp(article.created, 0) {
            write!(
                out,
                "{}  ·  ",
                timestamp
                    .with_timezone(&chrono::Local)
                    .format("%d.%m.%Y %H:%M")
            )
            .unwrap();
        }
        out.push_str("[К оглавлению](../index.md)\n");
        if !tags.is_empty() {
            out.push('\n');
            for tag in tags.lines() {
                write!(out, "#{}  ", label(tag)).unwrap();
            }
            out.push('\n');
        }
        out
    }

    pub(super) fn index(&self) -> String {
        let mut out = String::from("# Stash\n");
        for (section, title) in [
            ("notes", "Заметки"),
            ("tasks", "Задачи"),
            ("snippets", "Сниппеты"),
            ("files", "Файлы"),
            ("archive", "Архив"),
        ] {
            let mut first = true;
            for article in self.articles.iter().filter(|a| a.section == section) {
                if first {
                    write!(out, "\n## {title}\n\n").unwrap();
                    first = false;
                }
                let star = if article.starred { "★ " } else { "" };
                writeln!(
                    out,
                    "- {star}[{}]({})",
                    label(&article.title),
                    url(&article.path)
                )
                .unwrap();
                for target in &article.targets {
                    if matches!(target, Target::Task(..)) {
                        if let Some(item) = self.links.get(*target) {
                            writeln!(
                                out,
                                "  - [{}]({})",
                                label(&item.title),
                                self.locations[target]
                            )
                            .unwrap();
                        }
                    }
                }
                for (pos, file) in article.files.iter().enumerate() {
                    let path = &self.locations[&Target::File(article.id, pos)];
                    writeln!(out, "  - [{}]({path})", label(&file.name)).unwrap();
                }
            }
        }
        out
    }
}
