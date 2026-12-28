//! Single-line ==marks== in literal, source-aligned Markdown text events.
//! Work in source byte offsets so tags and task metadata keep their positions.
use super::*;

pub(super) fn fill(colors: &Palette) -> Color32 {
    crate::ui::theme::mix(colors.panel, colors.gold, 31)
}

/// Return the outside edges, including the delimiters, of non-overlapping marks.
pub(super) fn ranges(body: &str, span: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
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

pub(super) fn split(body: &str, span: Range<usize>, mut emit: impl FnMut(Range<usize>, bool)) {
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
