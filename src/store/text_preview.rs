//! Read the saved attachment, independently of the truncated search index.
//! Cursors are absolute byte offsets in the original file, including its BOM.
use super::{relocation, Attachment};
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

const PAGE: u64 = 48 * 1024;
const LOOKBACK: u64 = 4096;
const NOT_TEXT: &str = "Двоичный файл или неподдерживаемая кодировка";
const INVALID: &str = "Не удалось прочитать текст в указанной кодировке";

#[derive(Clone, Copy, Debug)]
pub enum TextRequest {
    First,
    Next(u64),
    Previous(u64),
    Last,
}

#[derive(Debug)]
pub struct TextPage {
    pub text: String,
    pub start: u64,
    pub end: u64,
    pub encoding: &'static str,
}

impl TextPage {
    pub fn number(&self) -> u64 {
        self.start.div_ceil(PAGE) + 1
    }

    pub fn count(file_size: u64) -> u64 {
        file_size.div_ceil(PAGE).max(1)
    }
}

pub fn read_text_page(file: &Attachment, request: TextRequest) -> Result<TextPage> {
    TextReader::open(file)?.read(request)
}

/// Reuse the validated handle and encoding while searching many pages. One-off
/// preview reads can still use `read_text_page` without retaining an open file.
pub struct TextReader {
    source: File,
    buffer: Vec<u8>,
    encoding: Encoding,
    size: u64,
}

impl TextReader {
    pub fn open(file: &Attachment) -> Result<Self> {
        let dir = file.path.parent().context("Файл недоступен")?;
        ensure!(
            relocation::real_dir(dir).unwrap_or(false)
                && dir
                    .parent()
                    .is_some_and(|p| relocation::real_dir(p).unwrap_or(false))
                && relocation::regular_file(&file.path).unwrap_or(false),
            "Файл недоступен или является ссылкой"
        );
        let mut source = File::open(&file.path).context("Не удалось открыть файл")?;
        let size = source.metadata()?.len();
        ensure!(size == file.size, "Размер вложения изменился");
        let mut prefix = vec![0; size.min(LOOKBACK) as usize];
        source.read_exact(&mut prefix)?;
        let encoding = Encoding::detect(&prefix)?;
        Ok(Self {
            source,
            buffer: prefix,
            encoding,
            size,
        })
    }

    pub fn read(&mut self, request: TextRequest) -> Result<TextPage> {
        let source = &mut self.source;
        let encoding = self.encoding;
        let size = self.size;
        let (cursor, backwards) = match request {
            TextRequest::First => (0, false),
            TextRequest::Next(offset) => (offset, false),
            TextRequest::Previous(offset) => (offset, true),
            TextRequest::Last => (size, true),
        };
        ensure!(cursor <= size, "Недопустимое смещение в файле");

        // Snap the same nominal boundary to the same nearby newline in either
        // direction. Going back to a page doesn't require scanning from the start.
        let page = cursor.div_ceil(PAGE).saturating_sub(u64::from(backwards));
        let boundary = if backwards {
            page * PAGE
        } else {
            ((page + 1) * PAGE).min(size)
        };
        let (base, limit) = if backwards {
            (boundary.saturating_sub(LOOKBACK), cursor)
        } else {
            (cursor, size.min(boundary + 4))
        };
        let bytes = &mut self.buffer;
        bytes.resize((limit - base) as usize, 0);
        source.seek(SeekFrom::Start(base))?;
        source
            .read_exact(bytes)
            .context("Не удалось прочитать файл")?;
        let offset = (boundary - base) as usize;
        let split = if boundary == 0 || boundary == size {
            offset
        } else {
            encoding.split(bytes, offset)
        };
        let (from, to) = if backwards {
            (split, bytes.len())
        } else {
            (0, split)
        };
        let start = base + from as u64;
        let end = base + to as u64;
        let skip = if start == 0 { encoding.bom_size() } else { 0 };
        let chunk = bytes.get(from + skip..to).context(INVALID)?;
        let (text, encoding) = encoding.decode(chunk)?;
        ensure!(
            !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t' | '\x0c' | '\x1b')),
            NOT_TEXT
        );
        Ok(TextPage {
            text,
            start,
            end,
            encoding,
        })
    }
}

#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16(bool),
    Windows1251,
}

impl Encoding {
    fn detect(prefix: &[u8]) -> Result<Self> {
        Ok(match prefix {
            [0xff, 0xfe, 0, 0, ..] | [0, 0, 0xfe, 0xff, ..] => bail!(NOT_TEXT),
            [0xff, 0xfe, ..] => Self::Utf16(true),
            [0xfe, 0xff, ..] => Self::Utf16(false),
            [0xef, 0xbb, 0xbf, ..] => Self::Utf8Bom,
            _ if prefix.contains(&0)
                || prefix.starts_with(b"%PDF-")
                || prefix.starts_with(b"\xff\xd8\xff") =>
            {
                bail!(NOT_TEXT)
            }
            // The prefix may stop in the middle of a valid UTF-8 character.
            _ if std::str::from_utf8(prefix).is_err_and(|e| e.error_len().is_some())
                && cyrillic(prefix) =>
            {
                Self::Windows1251
            }
            _ => Self::Utf8,
        })
    }

    fn bom_size(self) -> usize {
        match self {
            Self::Utf8Bom => 3,
            Self::Utf16(_) => 2,
            _ => 0,
        }
    }

    fn split(self, bytes: &[u8], at: usize) -> usize {
        let low = at.saturating_sub(LOOKBACK as usize);
        if let Self::Utf16(le) = self {
            let word = |pos| unit(&bytes[pos..], le);
            let mut i = at;
            while i >= low + 2 {
                if word(i - 2) == 10 {
                    return i;
                }
                i -= 2;
            }
            // Do not break a surrogate pair or CRLF on a very long line.
            return if at >= 2 && (matches!(word(at - 2), 0xd800..=0xdbff) || word(at - 2) == 13) {
                at - 2
            } else {
                at
            };
        }
        if let Some(i) = bytes[low..at].iter().rposition(|b| *b == b'\n') {
            return low + i + 1;
        }
        let mut i = at;
        if !matches!(self, Self::Windows1251) {
            while i > 0 && at - i < 3 && bytes[i] & 0xc0 == 0x80 {
                i -= 1;
            }
        }
        if i > 0 && bytes[i - 1] == b'\r' && bytes[i] == b'\n' {
            i -= 1;
        }
        i
    }

    fn decode(self, bytes: &[u8]) -> Result<(String, &'static str)> {
        if let Self::Utf16(le) = self {
            let (pairs, trailing) = bytes.as_chunks::<2>();
            ensure!(trailing.is_empty(), INVALID);
            let words = pairs.iter().map(|b| unit(b, le));
            let text = char::decode_utf16(words)
                .collect::<Result<String, _>>()
                .context(INVALID)?;
            return Ok((text, if le { "UTF-16 LE" } else { "UTF-16 BE" }));
        }
        if !matches!(self, Self::Windows1251) {
            if let Ok(text) = std::str::from_utf8(bytes) {
                return Ok((text.to_owned(), "UTF-8"));
            }
            ensure!(!matches!(self, Self::Utf8Bom), INVALID);
            ensure!(cyrillic(bytes), NOT_TEXT);
        }
        let text = bytes
            .iter()
            .map(|&b| cp1251(b))
            .collect::<Option<String>>()
            .context(NOT_TEXT)?;
        Ok((text, "Windows-1251"))
    }
}

fn unit(bytes: &[u8], le: bool) -> u16 {
    let pair = [bytes[0], bytes[1]];
    if le {
        u16::from_le_bytes(pair)
    } else {
        u16::from_be_bytes(pair)
    }
}

// Only fall back to the Russian Windows code page with evidence of a
// Cyrillic word. A malformed UTF-8 byte or repeated padding isn't enough.
fn cyrillic(bytes: &[u8]) -> bool {
    bytes
        .windows(2)
        .any(|pair| pair[0] != pair[1] && pair.iter().all(|b| matches!(b, 0xc0..=0xff)))
}

fn cp1251(b: u8) -> Option<char> {
    const SPECIAL: &str =
        "ЂЃ‚ѓ„…†‡€‰Љ‹ЊЌЋЏђ‘’“”•–—�™љ›њќћџ\u{a0}ЎўЈ¤Ґ¦§Ё©Є«¬\u{ad}®Ї°±Ііґµ¶·ё№є»јЅѕї";
    match b {
        0..=0x7f => Some(b as char),
        0x98 => None,
        0x80..=0xbf => SPECIAL.chars().nth((b - 0x80) as usize),
        _ => char::from_u32(0x410 + u32::from(b - 0xc0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write, path::Path};

    fn save(dir: &Path, bytes: &[u8]) -> Result<Attachment> {
        let path = dir.join("0.log");
        fs::write(&path, bytes)?;
        Ok(Attachment {
            path,
            name: "Журнал.log".into(),
            size: bytes.len() as u64,
            width_pct: None,
        })
    }

    fn check_pages(file: &Attachment, expected: &str, encoding: &str) -> Result<()> {
        let mut text = String::new();
        let mut request = TextRequest::First;
        let mut pages = Vec::new();
        loop {
            let page = read_text_page(file, request)?;
            assert_eq!(page.encoding, encoding);
            assert_eq!(page.number(), pages.len() as u64 + 1);
            assert!(page.end > page.start || file.size == 0);
            assert!(page.end - page.start <= PAGE + LOOKBACK);
            if let TextRequest::Next(cursor) = request {
                assert_eq!(cursor, page.start);
            }
            text.push_str(&page.text);
            let end = page.end;
            pages.push(page);
            if end == file.size {
                break;
            }
            request = TextRequest::Next(end);
        }
        assert_eq!(pages.len() as u64, TextPage::count(file.size));
        assert_eq!(text, expected);
        let mut request = TextRequest::Last;
        for page in pages.into_iter().rev() {
            let previous = read_text_page(file, request)?;
            assert_eq!((previous.start, previous.end), (page.start, page.end));
            assert_eq!(previous.text, page.text);
            request = TextRequest::Previous(page.start);
        }
        Ok(())
    }

    #[test]
    fn paging_preserves_every_character_and_line_ending_both_ways() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let page = PAGE as usize;
        for text in [
            String::new(),
            "Привет\r\n🙂\n  ".repeat(12_000),
            format!("{}🙂\r\n{}", "и".repeat(2047) + "a", "言".repeat(page)),
            format!("{}🙂\r\n{}", "x".repeat(page - 1), "y".repeat(page)),
            format!("{}\r\nend", "x".repeat(page - 1)),
            "a".repeat(page * 2),
        ] {
            for bom in ["", "\u{feff}"] {
                let bytes = format!("{bom}{text}");
                check_pages(&save(dir.path(), bytes.as_bytes())?, &text, "UTF-8")?;
            }
        }
        let lines = "123456789\r\n".repeat(page);
        let first = read_text_page(&save(dir.path(), lines.as_bytes())?, TextRequest::First)?;
        assert!(first.text.ends_with("\r\n"));
        Ok(())
    }

    #[test]
    fn utf16_does_not_split_surrogates_or_crlf() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for le in [true, false] {
            let code = "Ж".repeat(PAGE as usize / 2 - 2) + "🙂\r\n" + &"😀\r\n".repeat(16000);
            let bytes: Vec<_> = format!("\u{feff}{code}")
                .encode_utf16()
                .flat_map(|w| if le { w.to_le_bytes() } else { w.to_be_bytes() })
                .collect();
            check_pages(
                &save(dir.path(), &bytes)?,
                &code,
                if le { "UTF-16 LE" } else { "UTF-16 BE" },
            )?;
        }
        Ok(())
    }

    #[test]
    fn previews_cyrillic_windows_logs_but_not_binary_or_damaged_input() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cp =
            b"\xcf\xf0\xe8\xe2\xe5\xf2, \xec\xe8\xf0! \xa8\xe6 \xb97 \x97 \xab\xee\xea\xbb\r\n";
        check_pages(
            &save(dir.path(), &cp.repeat(5400))?,
            &"Привет, мир! Ёж №7 — «ок»\r\n".repeat(5400),
            "Windows-1251",
        )?;
        for bytes in [
            b"a\0b" as &[u8],
            b"%PDF-1.3\ntext",
            b"\xff\xd8\xff\xe0",
            b"\xff\xff\xff\xff",
            b"\x01\x03\x7f",
            b"\xef\xbb\xbf\xff",
            b"\xff\xfe\0\xd8",
            b"\xfe\xff\x41",
            b"\xf0\x9f",
        ] {
            assert!(read_text_page(&save(dir.path(), bytes)?, TextRequest::First).is_err());
        }
        Ok(())
    }

    #[test]
    fn jumps_to_tail_and_rejects_stale_missing_or_linked_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut file = save(dir.path(), &vec![b'a'; PAGE as usize])?;
        let mut out = fs::OpenOptions::new().write(true).open(&file.path)?;
        out.seek(SeekFrom::Start(32 * PAGE))?;
        out.write_all(&vec![b'z'; PAGE as usize])?;
        drop(out);
        assert!(read_text_page(&file, TextRequest::First).is_err());
        file.size = 33 * PAGE;
        let tail = read_text_page(&file, TextRequest::Last)?;
        assert_eq!(tail.text, "z".repeat(PAGE as usize));
        assert_eq!(tail.end, file.size);
        assert!(read_text_page(&file, TextRequest::Next(u64::MAX)).is_err());
        #[cfg(unix)]
        {
            let path = dir.path().join("link");
            std::os::unix::fs::symlink(&file.path, &path)?;
            assert!(read_text_page(
                &Attachment {
                    path,
                    ..file.clone()
                },
                TextRequest::Last
            )
            .is_err());
        }
        let missing = Attachment {
            path: dir.path().join("missing"),
            ..file
        };
        assert!(read_text_page(&missing, TextRequest::First).is_err());
        Ok(())
    }
}
