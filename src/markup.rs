//! One outline for the reader, link completion, and missing-heading checks.
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::ops::Range;

pub fn parse(body: &str) -> Parser<'_> {
    Parser::new_ext(
        body,
        Options::ENABLE_TASKLISTS
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_WIKILINKS
            | Options::ENABLE_TABLES,
    )
}

pub struct Section {
    pub title: String,
    level: HeadingLevel,
    pub heading: Range<usize>,
    pub end: usize,
}

pub fn outline(body: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let mut in_title = false;
    for (event, span) in parse(body).into_offset_iter() {
        match event {
            Event::Start(Tag::List(_) | Tag::BlockQuote(_)) => depth += 1,
            Event::End(TagEnd::List(_) | TagEnd::BlockQuote(_)) => depth -= 1,
            Event::Start(Tag::Heading { level, .. }) if depth == 0 => {
                while let Some(&index) = stack.last() {
                    if sections[index].level < level {
                        break;
                    }
                    sections[index].end = span.start;
                    stack.pop();
                }
                stack.push(sections.len());
                sections.push(Section {
                    title: String::new(),
                    level,
                    heading: span,
                    end: body.len(),
                });
                in_title = true;
            }
            Event::End(TagEnd::Heading(_)) => in_title = false,
            _ if in_title => {
                let title = &mut sections.last_mut().unwrap().title;
                match event {
                    Event::Text(s) if s.contains("==") && body[span.clone()] == *s => {
                        split(body, span, |r, _| title.push_str(&body[r]));
                    }
                    Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) => title.push_str(&s),
                    Event::SoftBreak | Event::HardBreak => title.push(' '),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    sections
}

/// Return the outside edges, including the delimiters, of non-overlapping marks.
pub fn ranges(body: &str, span: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut open = None;
    body[span.clone()]
        .match_indices("==")
        .filter_map(move |(offset, _)| {
            let start = span.start + offset;
            let end = start + 2;
            let left = &body[..start];
            let right = &body[end..];
            if left.ends_with('=')
                || right.starts_with('=')
                || left.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
            {
                return None;
            }
            let boundary = |c: char| !c.is_alphanumeric();
            if start > span.start
                && !left.ends_with(char::is_whitespace)
                && (end == span.end || right.starts_with(boundary))
            {
                if let Some(first) = open.take() {
                    return Some(first..end);
                }
            }
            if end < span.end
                && !right.starts_with(char::is_whitespace)
                && (start == span.start || left.ends_with(boundary))
            {
                open = Some(start);
            }
            None
        })
}

pub fn split(body: &str, span: Range<usize>, mut emit: impl FnMut(Range<usize>, bool)) {
    let mut cursor = span.start;
    for range in ranges(body, span.clone()) {
        if cursor < range.start {
            emit(cursor..range.start, false);
        }
        emit(range.start + 2..range.end - 2, true);
        cursor = range.end;
    }
    if cursor < span.end {
        emit(cursor..span.end, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_are_bounded_and_do_not_eat_operators_or_escapes() {
        let text = r"ёж ==важно==, ==ещё раз== и x==y==z \==нет== ===нет=== == нет == ==конец";
        let marked = ranges(text, 0..text.len())
            .map(|r| &text[r])
            .collect::<Vec<_>>();
        assert_eq!(marked, ["==важно==", "==ещё раз=="]);
    }
}
