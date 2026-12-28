//! Reassemble logical lines before applying regular expressions. Character
//! offsets are converted only once and mapped back to the original pages.
use super::search::{display_text, Block};
use crate::store::{Attachment, TextReader, TextRequest};
use anyhow::{bail, ensure};
use regex::{Regex, RegexBuilder};
use std::ops::Range;

const MAX_HITS: u64 = 1_000_000;
pub(super) fn compile(query: &str, regex: bool) -> Result<Regex, String> {
    let literal;
    let input = if regex {
        query
    } else {
        literal = regex::escape(query);
        literal.as_str()
    };
    RegexBuilder::new(input)
        .case_insensitive(true)
        .size_limit(2 * 1024 * 1024)
        .build()
        .map_err(|e| format!("Проверьте выражение. {e}"))
}

// The reader normally ends each page on a line break. When forced to split a
// long line, keep reading until a complete page group can be searched.
pub(super) fn groups(
    file: &Attachment,
    mut visit: impl FnMut(&str, &[(u64, usize)]) -> bool,
) -> anyhow::Result<()> {
    let mut source = TextReader::open(file)?;
    let mut offset = 0;
    let mut text = String::new();
    let mut pages = Vec::new();
    let mut chars = 0;
    loop {
        let page = source.read(TextRequest::Next(offset))?;
        let decoded = display_text(&page.text);
        chars += decoded.chars().count();
        pages.push((offset, chars));
        text.push_str(&decoded);
        offset = page.end;
        if offset == file.size || text.ends_with('\n') {
            if !visit(&text, &pages) || offset == file.size {
                break;
            }
            text.clear();
            pages.clear();
            chars = 0;
        } else {
            ensure!(text.len() < 2 * 1024 * 1024,
                "Слишком длинные строки для построчного поиска (предел 2 МБ). Попробуйте обычный поиск.");
        }
    }
    Ok(())
}

pub(super) fn scan(
    file: &Attachment,
    regex: &Regex,
    mut send: impl FnMut(Block) -> bool,
) -> anyhow::Result<()> {
    let mut total = 0;
    let mut truncated = false;
    groups(file, |text, pages| {
        let mut blocks: Vec<_> = pages
            .iter()
            .map(|(offset, _)| Block {
                offset: *offset,
                ..Block::default()
            })
            .collect();
        let mut last_byte = 0;
        let mut last_char = 0;
        let mut line_start = 0;
        'lines: for line in text.split('\n') {
            for found in regex.find_iter(line).filter(|m| !m.is_empty()) {
                if total == MAX_HITS {
                    truncated = true;
                    break 'lines;
                }
                let from = line_start + found.start();
                let start = last_char + text[last_byte..from].chars().count();
                let end = start + found.as_str().chars().count();
                last_char = end;
                last_byte = line_start + found.end();
                let first = pages.partition_point(|(_, limit)| *limit <= start);
                for i in first..pages.len() {
                    let base = if i == 0 { 0 } else { pages[i - 1].1 };
                    let limit = pages[i].1;
                    let block = &mut blocks[i];
                    let local: Range<usize> = start.saturating_sub(base)..end.min(limit) - base;
                    if i == first {
                        block.count += 1;
                    } else {
                        block.leading = local.end;
                    }
                    block.exact.push(local);
                    if limit >= end {
                        break;
                    }
                }
                total += 1;
            }
            line_start += line.len() + 1;
        }
        let mut first = total - blocks.iter().map(|b| b.count).sum::<u64>();
        for mut block in blocks {
            block.first = first;
            first += block.count;
            if !send(block) {
                return false;
            }
        }
        !truncated
    })?;
    if truncated {
        bail!("Показан первый миллион совпадений. Уточните выражение.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::files::preview::search::Search;
    use std::time::{Duration, Instant};

    #[test]
    fn regex_handles_unicode_lengths_anchors_and_split_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("0.log");
        let text = "x".repeat(48 * 1024 - 2) + "ABCD\r\nСбой 23\r\nсбой 456";
        std::fs::write(&path, &text).unwrap();
        let file = Attachment {
            path,
            name: "сервер.log".into(),
            size: text.len() as u64,
            width_pct: None,
        };
        let re = compile(r"^сбой \d+$|A.CD|^", true).unwrap();
        let mut search = Search::expression(&file, re);
        let deadline = Instant::now() + Duration::from_secs(3);
        while search.poll() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(search.error, None);
        assert_eq!(search.total, 3);
        assert_eq!(search.target(0), Some(0));
        assert_eq!(search.target(1), Some(48 * 1024));
        let ranges = search.ranges(48 * 1024, "CD\nСбой 23\nсбой 456").unwrap();
        assert_eq!(ranges.first, 0);
        assert_eq!(ranges.hits, vec![0..2, 3..10, 11..19]);
        assert!(compile("[", true).is_err());
    }
}
