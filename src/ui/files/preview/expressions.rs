//! Reassemble logical lines before applying regular expressions. Character
//! offsets are converted only once and mapped back to the original pages.
use super::search::{display_text, Block};
use crate::store::{Attachment, TextReader, TextRequest};
use anyhow::{bail, ensure};
use regex::{Regex, RegexBuilder};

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

#[derive(Clone, Copy)]
pub(super) struct Segment {
    offset: u64,
    origin: usize, // position in the visible page, in characters
    end: usize,    // cumulative position in the merged group
    complete: bool,
}

// Flush through the last complete line of every page. Only the unfinished
// line is kept across pages: repeated long records need not align with the
// reader's lookback window and should not exhaust a per-line memory bound.
pub(super) fn groups(
    file: &Attachment,
    mut visit: impl FnMut(&str, &[Segment]) -> bool,
) -> anyhow::Result<()> {
    const MAX_LINE: usize = 2 * 1024 * 1024;
    const TOO_LONG: &str =
        "Строка длиннее 2 МБ. Попробуйте обычный поиск без фильтра и регулярных выражений.";
    let mut source = TextReader::open(file)?;
    let mut offset = 0;
    let mut text = String::new();
    let mut pages = Vec::new();
    let mut chars = 0;
    loop {
        let page = source.read(TextRequest::Next(offset))?;
        let decoded = display_text(&page.text);
        let last = page.end == file.size;
        let cut = if last {
            decoded.len()
        } else {
            decoded.rfind('\n').map_or(0, |i| i + 1)
        };
        let (prefix, tail) = decoded.split_at(cut);
        let prefix_chars = prefix.chars().count();
        if !prefix.is_empty() {
            ensure!(
                text.len() + prefix.find('\n').unwrap_or(prefix.len()) <= MAX_LINE,
                TOO_LONG
            );
            text.push_str(prefix);
            pages.push(Segment {
                offset,
                origin: 0,
                end: chars + prefix_chars,
                complete: tail.is_empty(),
            });
            if !visit(&text, &pages) {
                break;
            }
            text.clear();
            pages.clear();
            chars = 0;
        }
        if !tail.is_empty() {
            ensure!(text.len() + tail.len() <= MAX_LINE, TOO_LONG);
            text.push_str(tail);
            chars += tail.chars().count();
            pages.push(Segment {
                offset,
                origin: prefix_chars,
                end: chars,
                complete: true,
            });
        }
        if last {
            break;
        }
        offset = page.end;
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
    let mut overflow = false;
    let mut pending: Option<Block> = None;
    groups(file, |text, pages| {
        let mut blocks: Vec<_> = pages
            .iter()
            .map(|segment| Block {
                offset: segment.offset,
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
                let first = pages.partition_point(|segment| segment.end <= start);
                for i in first..pages.len() {
                    let base = if i == 0 { 0 } else { pages[i - 1].end };
                    let limit = pages[i].end;
                    let origin = pages[i].origin;
                    let block = &mut blocks[i];
                    // Positions are character indices, never UTF-8 byte
                    // offsets in a transcoded page (e.g. Windows-1251).
                    let (Ok(a), Ok(b)) = (
                        u16::try_from(origin + start.saturating_sub(base)),
                        u16::try_from(origin + (end.min(limit) - base)),
                    ) else {
                        overflow = true;
                        return false;
                    };
                    if i == first {
                        block.count += 1;
                    } else {
                        block.leading = usize::from(b);
                    }
                    block.exact.push(a..b);
                    if limit >= end {
                        break;
                    }
                }
                total += 1;
            }
            line_start += line.len() + 1;
        }
        let mut first = total - blocks.iter().map(|b| b.count).sum::<u64>();
        for (mut block, segment) in blocks.into_iter().zip(pages) {
            block.first = first;
            first += block.count;
            if let Some(mut prefix) = pending.take() {
                debug_assert_eq!(prefix.offset, block.offset);
                prefix.count += block.count;
                prefix.exact.append(&mut block.exact);
                block = prefix;
            }
            if !segment.complete && !truncated {
                pending = Some(block);
            } else {
                // A long-lived pinned expression should not retain spare
                // capacity in each page of a dense scan.
                block.exact.shrink_to_fit();
                if !send(block) {
                    return false;
                }
            }
        }
        !truncated
    })?;
    ensure!(!overflow, "Страница слишком велика для подсветки.");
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
    fn compact_offsets_cover_a_full_page_with_maximum_lookback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dense.log");
        // The last newline is at the very start of the 4 KiB lookback.
        // The following page can therefore be longer than 48 KiB.
        let page = 48 * 1024;
        let split = page - 4096 + 1;
        let text = "a".repeat(split - 1) + "\n" + &"x".repeat(2 * page - split);
        std::fs::write(&path, &text).unwrap();
        let file = Attachment {
            path,
            name: "dense.log".into(),
            size: text.len() as u64,
            width_pct: None,
        };
        let mut pages = Vec::new();
        scan(&file, &compile("x", true).unwrap(), |p| {
            pages.push(p);
            true
        })
        .unwrap();
        assert_eq!(pages.len(), 2);
        let matches = &pages[1].exact;
        let n = 2 * page - split;
        assert_eq!(matches.len(), n);
        assert_eq!(std::mem::size_of_val(&matches[..]), 4 * n);
        assert_eq!(matches[0], 0..1);
        assert_eq!(matches[n - 1], (n as u16 - 1)..n as u16);
    }

    #[test]
    fn long_records_that_split_every_page_do_not_exhaust_the_line_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("batch.log");
        let record = "WARN ".to_owned() + &"x".repeat(8192 - 6) + "\n";
        // Every newline nearest a 48 KiB page boundary comes five bytes
        // after it. The reader must force a split on every page.
        let text = "head\n".to_owned() + &record.repeat(400);
        std::fs::write(&path, &text).unwrap();
        let file = Attachment {
            path,
            name: "batch.log".into(),
            size: text.len() as u64,
            width_pct: None,
        };
        let re = compile("^WARN", true).unwrap();
        let mut pages = Vec::new();
        scan(&file, &re, |p| {
            pages.push(p);
            true
        })
        .unwrap();
        assert_eq!(pages.iter().map(|p| p.count).sum::<u64>(), 400);
        assert!(pages
            .windows(2)
            .all(|p| p[0].offset < p[1].offset && p[0].first + p[0].count == p[1].first));
        assert_eq!(pages[0].exact[5], 40965..40969);
        assert_eq!(pages[1].exact[0], 5..9);
        let mut lines = 0;
        groups(&file, |group, _| {
            lines += group.lines().count();
            true
        })
        .unwrap();
        assert_eq!(lines, 401);
    }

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
