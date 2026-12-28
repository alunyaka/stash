//! Streaming search over the same pages as the viewer. Never retain the
//! decoded file. For literal queries only the visible page needs
//! exact ranges, the worker returns counts and byte offsets for navigation.
use crate::store::{Attachment, TextReader, TextRequest};
use std::{
    borrow::Cow,
    ops::Range,
    sync::{mpsc, Arc},
};

// Shorter than even a full page of four-byte characters, so a match can
// straddle one forced boundary on a very long line, never two.
pub(super) const MAX_QUERY: usize = 4096;

pub(in crate::ui::files) fn display_text(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    let mut normalized = text.replace("\r\n", "\n");
    if normalized.contains('\r') {
        normalized = normalized.replace('\r', "\n");
    }
    Cow::Owned(normalized)
}

// Work in Unicode character positions, like egui's galley. Preserve the
// original text and offsets even where a lowercase letter uses fewer bytes.
fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap()
    }
}

struct Pattern {
    term: Vec<char>,
    fallback: Vec<usize>,
}

impl Pattern {
    fn new(query: &str) -> Self {
        let term: Vec<char> = display_text(query).chars().map(fold).collect();
        let mut fallback = vec![0; term.len()];
        for i in 1..term.len() {
            let mut n = fallback[i - 1];
            while n > 0 && term[n] != term[i] {
                n = fallback[n - 1];
            }
            fallback[i] = n + usize::from(term[n] == term[i]);
        }
        Self { term, fallback }
    }

    // KMP prefix state carries across page boundaries. Report non-overlapping
    // hits so a long run of identical characters stays cheap to highlight.
    fn scan(&self, text: &str, mut matched: usize, mut hit: impl FnMut(usize)) -> usize {
        for (i, c) in text.chars().map(fold).enumerate() {
            while matched > 0 && self.term[matched] != c {
                matched = self.fallback[matched - 1];
            }
            if c == self.term[matched] {
                matched += 1;
                if matched == self.term.len() {
                    hit(i + 1);
                    matched = 0;
                }
            }
        }
        matched
    }
}

#[derive(Default, Debug)]
pub(super) struct Block {
    // Regex hits are local to one 48 KiB page plus at most 4 KiB
    // of lookback. Expand only the page currently being drawn.
    pub exact: Vec<Range<u16>>,
    pub offset: u64,
    pub first: u64, // zero-based global ordinal of the first hit starting here
    pub count: u64,
    pub leading: usize,  // continuation of a hit from the previous page
    pub trailing: usize, // beginning of a hit finishing on the next page
}

fn scan_file(
    file: &Attachment,
    pattern: &Pattern,
    mut send: impl FnMut(Block) -> bool,
) -> anyhow::Result<()> {
    let mut source = TextReader::open(file)?;
    let multiline = pattern.term.contains(&'\n');
    let mut offset = 0;
    let mut matched = 0;
    let mut previous: Option<Block> = None;
    loop {
        let page = source.read(TextRequest::Next(offset))?;
        let mut block = Block {
            offset,
            ..Block::default()
        };
        // Ordinary single-line searches do not need an extra allocation per
        // page. A pasted multiline query does need the same newlines as the UI.
        let text = if multiline {
            display_text(&page.text)
        } else {
            Cow::Borrowed(page.text.as_str())
        };
        matched = pattern.scan(&text, matched, |end| {
            // A hit belongs to the page it starts on. Remember the two
            // fragments for painting but count the occurrence only once.
            if end < pattern.term.len() {
                let prev = previous.as_mut().expect("match spans two pages");
                prev.trailing = pattern.term.len() - end;
                prev.count += 1;
                block.leading = end;
            } else {
                block.count += 1;
            }
        });
        if let Some(prev) = previous {
            block.first = prev.first + prev.count;
            if !send(prev) {
                return Ok(());
            }
        }
        if page.end == file.size {
            send(block);
            return Ok(());
        }
        offset = page.end;
        previous = Some(block);
    }
}

pub(super) struct Search {
    pattern: Arc<Pattern>,
    inbox: Option<mpsc::Receiver<Result<Block, String>>>,
    pages: Vec<Block>,
    pub total: u64,
    pub error: Option<String>,
}

impl Search {
    pub fn start(file: &Attachment, query: &str) -> Self {
        Self::spawn(file, query, None)
    }

    pub fn expression(file: &Attachment, regex: regex::Regex) -> Self {
        Self::spawn(file, "", Some(regex))
    }

    fn spawn(file: &Attachment, query: &str, regex: Option<regex::Regex>) -> Self {
        let pattern = Arc::new(Pattern::new(query));
        let needle = pattern.clone();
        let file = file.clone();
        // Dropping the receiver cancels an old query at the next page. Limit
        // the queue even if the window stops painting during a fast scan.
        let (tx, rx) = mpsc::sync_channel(512);
        let worker = std::thread::Builder::new()
            .name("stash-file-search".into())
            .spawn(move || {
                let send = |page| tx.send(Ok(page)).is_ok();
                let result = if let Some(regex) = regex {
                    super::expressions::scan(&file, &regex, send)
                } else {
                    scan_file(&file, &needle, send)
                };
                if let Err(err) = result {
                    let _ = tx.send(Err(err.to_string()));
                }
            });
        Self {
            pattern,
            inbox: Some(rx),
            pages: Vec::new(),
            total: 0,
            error: worker.err().map(|e| e.to_string()),
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.inbox else { return false };
        // Bound one UI frame even if a producer is filling the channel.
        for _ in 0..1024 {
            match rx.try_recv() {
                Ok(Ok(block)) => {
                    self.total = block.first + block.count;
                    if block.count > 0 || block.leading > 0 {
                        self.pages.push(block);
                    }
                }
                Ok(Err(error)) => self.error = Some(error),
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.inbox = None;
                    return false;
                }
            }
        }
        true
    }

    pub fn target(&self, ordinal: u64) -> Option<u64> {
        let i = self.pages.partition_point(|p| p.first + p.count <= ordinal);
        self.pages.get(i).map(|p| p.offset)
    }

    pub fn ranges(&self, offset: u64, text: &str) -> Option<Ranges> {
        let i = self
            .pages
            .binary_search_by_key(&offset, |p| p.offset)
            .ok()?;
        let block = &self.pages[i];
        if !block.exact.is_empty() {
            return Some(Ranges {
                offset,
                first: block.first - u64::from(block.leading > 0),
                hits: block
                    .exact
                    .iter()
                    .map(|r| usize::from(r.start)..usize::from(r.end))
                    .collect(),
            });
        }
        let mut hits = Vec::with_capacity(block.count as usize + 1);
        let len = self.pattern.term.len();
        let prefix = if block.leading > 0 {
            len - block.leading
        } else {
            0
        };
        self.pattern
            .scan(text, prefix, |end| hits.push(end.saturating_sub(len)..end));
        if block.trailing > 0 {
            let end = text.chars().count();
            hits.push(end.saturating_sub(block.trailing)..end);
        }
        Some(Ranges {
            offset,
            first: block.first - u64::from(block.leading > 0),
            hits,
        })
    }
}

pub(super) struct Ranges {
    pub offset: u64,
    pub first: u64,
    pub hits: Vec<Range<usize>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::read_text_page;
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    fn attachment(dir: &Path, bytes: &[u8]) -> Attachment {
        let path = dir.join("0.log");
        std::fs::write(&path, bytes).unwrap();
        Attachment {
            path,
            name: "сервер.log".into(),
            size: bytes.len() as u64,
            width_pct: None,
        }
    }

    fn run(file: &Attachment, query: &str) -> Search {
        let mut search = Search::start(file, query);
        let deadline = Instant::now() + Duration::from_secs(5);
        while search.poll() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(search.error, None);
        search
    }

    #[test]
    fn finds_literal_text_after_crlf_in_windows_encodings() {
        let dir = tempfile::tempdir().unwrap();
        let text = "Я\r\nОШИБКА [1]\r\nошибка [1]";
        let utf16: Vec<_> = format!("\u{feff}{text}")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let cp1251 = b"\xdf\r\n\xce\xd8\xc8\xc1\xca\xc0 [1]\r\n\xee\xf8\xe8\xe1\xea\xe0 [1]";
        for bytes in [text.as_bytes(), &utf16, cp1251] {
            let file = attachment(dir.path(), bytes);
            let search = run(&file, "ошибка [1]");
            assert_eq!(search.total, 2);
            let hits = search.ranges(0, &display_text(text)).unwrap();
            assert_eq!(hits.hits, vec![2..12, 13..23]);
            let pasted = run(&file, "я\r\nошибка");
            assert_eq!(pasted.total, 1);
            assert_eq!(pasted.ranges(0, &display_text(text)).unwrap().hits[0], 0..8);
        }
    }

    #[test]
    fn long_line_boundary_match_is_navigable_once_and_highlighted_on_both_pages() {
        let dir = tempfile::tempdir().unwrap();
        let page_size = 48 * 1024;
        let text = "x".repeat(page_size - 2) + "ABABA ABABA";
        let file = attachment(dir.path(), text.as_bytes());
        let search = run(&file, "ababa");
        assert_eq!(search.total, 2);
        assert_eq!(search.target(0), Some(0));
        assert_eq!(search.target(1), Some(page_size as u64));
        assert_eq!(search.target(2), None);
        let (first, second) = text.split_at(page_size);
        let left = search.ranges(0, first).unwrap();
        let right = search.ranges(page_size as u64, second).unwrap();
        assert_eq!(left.hits[0], page_size - 2..page_size);
        assert_eq!(right.first, left.first);
        assert_eq!(right.hits, vec![0..3, 4..9]);
    }

    #[test]
    fn far_matches_use_actual_file_offsets_and_dense_hits_only_store_counts() {
        let dir = tempfile::tempdir().unwrap();
        let text = "0123456789\r\n".repeat(50_000) + "Хвост";
        let file = attachment(dir.path(), text.as_bytes());
        let sparse = run(&file, "ХВОСТ");
        assert_eq!(sparse.total, 1);
        let offset = sparse.target(0).unwrap();
        assert!(offset > 512 * 1024);
        let page = read_text_page(&file, TextRequest::Next(offset)).unwrap();
        assert!(page.text.ends_with("Хвост"));
        let dense = run(&file, "1");
        assert_eq!(dense.total, 50_000);
        assert_eq!(
            dense.pages.len() as u64,
            crate::store::TextPage::count(file.size)
        );
        let mut sent = 0;
        scan_file(&file, &Pattern::new("missing"), |_| {
            sent += 1;
            false
        })
        .unwrap();
        assert_eq!(sent, 1);
    }
}
