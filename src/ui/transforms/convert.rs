use anyhow::{ensure, Context as _, Result};
use base64::{engine::general_purpose::*, Engine as _};
use chrono::{DateTime, NaiveDate, NaiveDateTime, SecondsFormat};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use regex::{Regex, RegexBuilder};
use std::{
    collections::HashSet,
    fmt::Write,
    net::IpAddr,
    time::{Duration, Instant},
};

pub(super) const MAX_INPUT: usize = 2 * 1024 * 1024;
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Json,
    Xml,
    Sql,
    Base64,
    Unbase64,
    Url,
    Unurl,
    UnixDate,
    DateUnix,
    Hex,
    Unhex,
    Unique,
    Sort,
    Ip,
    Domains,
    Urls,
    Hashes,
    Regex,
}

impl Op {
    pub(crate) const ALL: &'static [Self] = &[
        Self::Json,
        Self::Xml,
        Self::Sql,
        Self::Base64,
        Self::Unbase64,
        Self::Url,
        Self::Unurl,
        Self::UnixDate,
        Self::DateUnix,
        Self::Hex,
        Self::Unhex,
        Self::Unique,
        Self::Sort,
        Self::Ip,
        Self::Domains,
        Self::Urls,
        Self::Hashes,
        Self::Regex,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Json => "Форматировать JSON",
            Self::Xml => "Форматировать XML",
            Self::Sql => "Форматировать SQL",
            Self::Base64 => "Кодировать в Base64",
            Self::Unbase64 => "Декодировать Base64",
            Self::Url => "Кодировать часть URL",
            Self::Unurl => "Декодировать URL",
            Self::UnixDate => "Unix-время → дата UTC",
            Self::DateUnix => "Дата → Unix-время",
            Self::Hex => "Текст UTF-8 → Hex",
            Self::Unhex => "Hex → текст UTF-8",
            Self::Unique => "Удалить дубли строк",
            Self::Sort => "Сортировать строки",
            Self::Ip => "Извлечь IP-адреса",
            Self::Domains => "Извлечь домены",
            Self::Urls => "Извлечь URL",
            Self::Hashes => "Извлечь хеши",
            Self::Regex => "Замена по регулярному выражению (regex)",
        }
    }

    pub(super) fn guess(text: &str) -> Self {
        let s = text.trim();
        if s.starts_with(['[', '{']) {
            Self::Json
        } else if s.starts_with('<') {
            Self::Xml
        } else if s.parse::<i64>().is_ok() {
            Self::UnixDate
        } else if s.contains('%') {
            Self::Unurl
        } else if s.starts_with("http") {
            Self::Urls
        } else if s.split_whitespace().next().is_some_and(|s| {
            matches!(
                s.to_ascii_uppercase().as_str(),
                "SELECT" | "INSERT" | "DELETE" | "UPDATE" | "WITH" | "CREATE"
            )
        }) {
            Self::Sql
        } else if s.contains('\n') {
            Self::Unique
        } else {
            Self::Base64
        }
    }

    pub(super) fn apply(self, text: &str, pattern: &str, replacement: &str) -> Result<String> {
        ensure!(text.len() <= MAX_INPUT, "Выберите до 2 МБ текста");
        let out = match self {
            Self::Json => crate::ui::files::tools::json::pretty_text(text)?,
            Self::Xml => xml(text)?,
            Self::Sql => {
                // SQL is formatted as text. Never execute it, even for validation.
                ensure!(
                    text.len() <= 65536
                        && text.matches('(').count()
                            + text.to_ascii_lowercase().matches("case").count()
                            <= 512,
                    "Для SQL выберите фрагмент до 64 КБ и 512 скобок или CASE"
                );
                sqlformat::format(
                    text,
                    &sqlformat::QueryParams::None,
                    &sqlformat::FormatOptions::default(),
                )
            }
            Self::Base64 => STANDARD.encode(text),
            Self::Unbase64 => {
                let input: Vec<_> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
                let bytes = [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
                    .iter()
                    .find_map(|engine| engine.decode(&input).ok())
                    .context("Некорректный Base64")?;
                String::from_utf8(bytes).context("В Base64 нет корректного текста UTF-8")?
            }
            Self::Url => {
                const ENCODE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
                    .remove(b'-')
                    .remove(b'.')
                    .remove(b'_')
                    .remove(b'~');
                utf8_percent_encode(text, ENCODE).to_string()
            }
            Self::Unurl => {
                for (offset, _) in text.match_indices('%') {
                    ensure!(
                        text.as_bytes()
                            .get(offset + 1..offset + 3)
                            .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit)),
                        "После % нужны две шестнадцатеричные цифры"
                    );
                }
                percent_decode_str(text)
                    .decode_utf8()
                    .context("В URL нет корректного текста UTF-8")?
                    .into_owned()
            }
            Self::Hex => {
                let mut out = String::with_capacity(text.len() * 2);
                for b in text.bytes() {
                    write!(out, "{b:02x}")?;
                }
                out
            }
            Self::Unhex => {
                let input: Vec<_> = text
                    .split_whitespace()
                    .flat_map(|s| s.strip_prefix("0x").unwrap_or(s).bytes())
                    .collect();
                ensure!(
                    !input.is_empty()
                        && input.len() % 2 == 0
                        && input.iter().all(u8::is_ascii_hexdigit),
                    "Нужны пары шестнадцатеричных цифр"
                );
                let bytes = input
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
                    .collect();
                String::from_utf8(bytes).context("В Hex нет корректного текста UTF-8")?
            }
            Self::UnixDate => {
                let value = text
                    .trim()
                    .parse::<i64>()
                    .context("Введите Unix-время в секундах или миллисекундах")?;
                if text.trim().trim_start_matches(['-', '+']).len() >= 12 {
                    DateTime::from_timestamp_millis(value)
                } else {
                    DateTime::from_timestamp(value, 0)
                }
                .context("Дата за пределами допустимого диапазона")?
                .to_rfc3339_opts(SecondsFormat::AutoSi, true)
            }
            Self::DateUnix => {
                let t = text.trim();
                let date = DateTime::parse_from_rfc3339(t)
                    .map(|d| d.naive_utc())
                    .ok()
                    .or_else(|| {
                        [
                            "%Y-%m-%d %H:%M:%S%.f",
                            "%Y-%m-%dT%H:%M:%S%.f",
                            "%d.%m.%Y %H:%M:%S%.f",
                            "%Y-%m-%d %H:%M",
                            "%d.%m.%Y %H:%M",
                        ]
                        .iter()
                        .find_map(|fmt| NaiveDateTime::parse_from_str(t, fmt).ok())
                    })
                    .or_else(|| {
                        ["%Y-%m-%d", "%d.%m.%Y"].iter().find_map(|fmt| {
                            NaiveDate::parse_from_str(t, fmt).ok()?.and_hms_opt(0, 0, 0)
                        })
                    })
                    .context("Введите дату в формате 2026-03-01 14:30 или ISO 8601")?
                    .and_utc();
                if date.timestamp_subsec_nanos() != 0 {
                    date.timestamp_millis().to_string()
                } else {
                    date.timestamp().to_string()
                }
            }
            Self::Unique | Self::Sort => {
                let mut lines: Vec<_> = text.lines().collect();
                if self == Self::Unique {
                    let mut seen = HashSet::new();
                    lines.retain(|line| seen.insert(*line));
                } else {
                    lines.sort_unstable();
                }
                let sep = if text.contains("\r\n") { "\r\n" } else { "\n" };
                let mut out = lines.join(sep);
                if text.ends_with('\n') {
                    out.push_str(sep);
                }
                out
            }
            Self::Regex => replace(text, pattern, replacement)?,
            _ => self.extract(text)?,
        };
        ensure!(out.len() <= MAX_OUTPUT, "Результат превышает 8 МБ");
        ensure!(
            !out.contains('\0'),
            "Обнаружен нулевой байт. Выберите текстовые данные"
        );
        Ok(out)
    }

    fn extract(self, text: &str) -> Result<String> {
        let pattern = match self {
            Self::Ip => r"(?i)\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b|[0-9a-f]*:[0-9a-f:]*:[0-9a-f:.]*",
            Self::Domains => {
                r"(?i)\b(?:[\p{L}\d](?:[\p{L}\d-]{0,61}[\p{L}\d])?\.)+(?:[\p{L}]{2,63}|xn--[a-z0-9-]{2,59})\b"
            }
            Self::Urls => r#"(?i)\b(?:https?|ftp)://[^\s<>"'\x60]+"#,
            Self::Hashes => {
                r"(?i)\b(?:[a-f0-9]{32}|[a-f0-9]{40}|[a-f0-9]{64}|[a-f0-9]{96}|[a-f0-9]{128})\b"
            }
            _ => unreachable!(),
        };
        let re = Regex::new(pattern)?;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for found in re.find_iter(text) {
            let item = match self {
                Self::Ip => {
                    let s = found.as_str().trim_matches('.');
                    let Ok(ip) = s.parse::<IpAddr>() else {
                        continue;
                    };
                    ip.to_string()
                }
                Self::Urls => {
                    let mut url = found
                        .as_str()
                        .trim_end_matches(['.', ',', ';', ':', '!', '?', '}', '»']);
                    for (left, right) in [('(', ')'), ('[', ']')] {
                        if url.ends_with(right)
                            && url.matches(right).count() > url.matches(left).count()
                        {
                            url = &url[..url.len() - 1];
                        }
                    }
                    if url.ends_with("://") {
                        continue;
                    }
                    url.to_owned()
                }
                _ => found.as_str().to_lowercase(),
            };
            if seen.insert(item.clone()) {
                items.push(item);
            }
        }
        ensure!(!items.is_empty(), "Совпадений нет");
        Ok(items.join("\n"))
    }
}

fn replace(text: &str, pattern: &str, replacement: &str) -> Result<String> {
    ensure!(!pattern.is_empty(), "Введите выражение для поиска");
    ensure!(
        pattern.len() <= 4096 && replacement.len() <= 4096,
        "Длина каждого поля ограничена 4 КБ"
    );
    let re = RegexBuilder::new(pattern)
        .size_limit(2 * 1024 * 1024)
        .build()
        .context("Некорректное регулярное выражение")?;
    let mut out = String::new();
    let mut last = 0;
    let refs = replacement.matches('$').count();
    let started = Instant::now();
    for (n, caps) in re.captures_iter(text).enumerate() {
        ensure!(
            started.elapsed() < Duration::from_secs(3),
            "Поиск занимает слишком много времени. Выберите меньший фрагмент"
        );
        ensure!(
            n < 100_000,
            "Более 100 000 совпадений. Выберите меньший фрагмент"
        );
        let matched = caps.get(0).unwrap();
        out.push_str(&text[last..matched.start()]);
        // Check before expansion. A short template can repeat a very large match.
        ensure!(
            out.len() + replacement.len() + refs * matched.len() <= MAX_OUTPUT,
            "Слишком большой результат замены"
        );
        caps.expand(replacement, &mut out);
        last = matched.end();
    }
    out.push_str(&text[last..]);
    Ok(out)
}

// Reuse original source slices so attribute quoting, entity references,
// CDATA and mixed content are retained. External entities and DTDs stay off.
fn xml(text: &str) -> Result<String> {
    fn element(
        node: roxmltree::Node<'_, '_>,
        text: &str,
        out: &mut String,
        depth: usize,
    ) -> Result<()> {
        ensure!(
            depth <= 128 && out.len() <= MAX_OUTPUT,
            "Слишком большой или глубоко вложенный XML"
        );
        let range = node.range();
        if !node.is_element()
            || !node.children().any(|c| !c.is_text())
            || node.attribute(("http://www.w3.org/XML/1998/namespace", "space")) == Some("preserve")
            || node.children().any(|c| {
                c.is_text()
                    && !text[c.range()]
                        .trim_matches([' ', '\t', '\n', '\r'])
                        .is_empty()
            })
        {
            out.push_str(&text[range]);
            return Ok(());
        }
        out.push_str(&text[range.start..node.first_child().unwrap().range().start]);
        for child in node.children().filter(|c| !c.is_text()) {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', 2 * depth + 2));
            element(child, text, out, depth + 1)?;
        }
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', 2 * depth));
        out.push_str(&text[node.last_child().unwrap().range().end..range.end]);
        Ok(())
    }
    let opts = roxmltree::ParsingOptions {
        nodes_limit: 100_000,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(text, opts)
        .map_err(|e| anyhow::anyhow!("Некорректный XML. {e}"))?;
    let root = doc.root_element();
    let mut out = text[..root.range().start].to_owned();
    element(root, text, &mut out, 0)?;
    out.push_str(&text[root.range().end..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Op::*;
    fn run(op: Op, input: &str) -> String {
        op.apply(input, "", "").unwrap()
    }

    #[test]
    fn encodings_round_trip_and_reject_malformed_input() {
        let text = "Код + / 🙂\n\r!";
        for (encode, decode, bad) in [
            (Base64, Unbase64, "++!x"),
            (Hex, Unhex, "0af"),
            (Url, Unurl, "a%4Z"),
        ] {
            assert_eq!(run(decode, &run(encode, text)), text);
            assert!(decode.apply(bad, "", "").is_err());
        }
        assert_eq!(run(Url, "a b+c%/d~_."), "a%20b%2Bc%25%2Fd~_.");
        assert_eq!(run(Unurl, "a+b%20c"), "a+b c");
        assert_eq!(run(Unhex, "0x41 42 43"), "ABC");
        assert!(Unhex.apply("ff", "", "").is_err());
        assert_eq!(run(Unbase64, "Zg\n"), "f");
    }

    #[test]
    fn formatting_preserves_literals_duplicates_and_mixed_content() {
        let json = run(Json, r#"{"key":1.00,"key":1e309}"#);
        assert!(json.contains("\n  \"key\": 1.00,\n  \"key\": 1e309"));
        let src="<?xml version='1.0'?><doc><a id='2'>текст <b/> &amp; !</a><!--comment--><c><![CDATA[x&y]]></c></doc>";
        let out = run(Xml, src);
        assert_eq!(out,"<?xml version='1.0'?><doc>\n  <a id='2'>текст <b/> &amp; !</a>\n  <!--comment-->\n  <c><![CDATA[x&y]]></c>\n</doc>");
        assert_eq!(run(Xml, &out), out);
        let spaced = "<a xml:space='preserve'><x/><x/></a>";
        assert_eq!(run(Xml, spaced), spaced);
        assert!(Xml
            .apply("<!DOCTYPE x [<!ENTITY z 'abc'>]><x>&z;</x>", "", "")
            .is_err());
        assert!(Xml.apply("<x></y>", "", "").is_err());
        let sql = run(
            Sql,
            "select id, name from people where status='alpha beta';",
        );
        assert!(sql.contains("'alpha beta'") && sql.contains('\n'), "{sql}");
    }

    #[test]
    fn timestamp_units_and_timezone() {
        assert_eq!(run(UnixDate, "-1"), "1969-12-31T23:59:59Z");
        assert_eq!(run(DateUnix, "1970-01-01T03:00:00+03:00"), "0");
        assert_eq!(run(DateUnix, "02.01.1970 12:00"), "129600");
        assert_eq!(
            run(DateUnix, &run(UnixDate, "1712123456789")),
            "1712123456789"
        );
    }

    #[test]
    fn line_endings_regex_groups_and_limits() {
        let text = "Я\r\nБ\r\nЯ\r\n";
        assert_eq!(run(Unique, text), "Я\r\nБ\r\n");
        assert_eq!(run(Sort, text), "Б\r\nЯ\r\nЯ\r\n");
        assert_eq!(run(Unique, "b\na\nb"), "b\na");
        assert_eq!(
            Regex
                .apply("a=1 b=2", r"(\w+)=(?<number>\d+)", "${number}-$1")
                .unwrap(),
            "1-a 2-b"
        );
        assert!(Regex.apply("", "[", "").is_err());
        assert!(Regex
            .apply(&"b".repeat(10_000), "(b+)", &"$1".repeat(1000))
            .is_err());
        assert!(Hex.apply(&"x".repeat(MAX_INPUT + 1), "", "").is_err());
    }

    #[test]
    fn extract_unique_valid_matches_in_source_order() {
        assert_eq!(
            run(
                Ip,
                "src:192.0.2.7:8080 999.4.3.2 [2001:db8::1]:443 192.0.2.7"
            ),
            "192.0.2.7\n2001:db8::1"
        );
        assert_eq!(
            run(
                Domains,
                "HTTPS://Example.org x@пример.рф, foo.example.org. EXAMPLE.ORG"
            ),
            "example.org\nпример.рф\nfoo.example.org"
        );
        assert_eq!(
            run(
                Urls,
                "See (https://example.org/a(b)) and https://example.net."
            ),
            "https://example.org/a(b)\nhttps://example.net"
        );
        assert_eq!(
            run(
                Hashes,
                &format!("{} {} {}", "a".repeat(32), "B".repeat(64), "f".repeat(33))
            ),
            format!("{}\n{}", "a".repeat(32), "b".repeat(64))
        );
        assert!(Ip.apply("999.9.9.9", "", "").is_err());
    }
}
