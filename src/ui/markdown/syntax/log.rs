//! Recognize common log timestamps and severity tokens independently of
//! delimiters. Keep arbitrary messages, paths and stack traces as plain text.
use super::{mix, word_len, CodeColors, Color32};

fn shape(bytes: &[u8], pattern: &[u8]) -> bool {
    bytes.len() >= pattern.len()
        && bytes.iter().zip(pattern).all(|(&ch, &expected)| {
            if expected == b'0' {
                ch.is_ascii_digit()
            } else {
                ch == expected
            }
        })
}

fn timestamp(bytes: &[u8]) -> usize {
    let date = if shape(bytes, b"0000-00-00")
        || shape(bytes, b"00.00.0000")
        || shape(bytes, b"0000/00/00")
    {
        10
    } else {
        0
    };
    let time = if date == 0 {
        0
    } else if matches!(bytes.get(date), Some(b'T' | b' ')) {
        date + 1
    } else {
        return date;
    };
    if !shape(&bytes[time..], b"00:00:00") {
        return date;
    }
    let mut end = time + 8;
    if matches!(bytes.get(end), Some(b'.' | b','))
        && bytes.get(end + 1).is_some_and(u8::is_ascii_digit)
    {
        end += 1;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
    }
    match bytes.get(end) {
        Some(b'Z') => end + 1,
        Some(b'+' | b'-') if shape(&bytes[end + 1..], b"00:00") => end + 6,
        _ => end,
    }
}

pub(super) fn token(text: &str, p: &CodeColors) -> (usize, Color32) {
    let c = text.chars().next().unwrap();
    if c.is_ascii_digit() {
        let n = timestamp(text.as_bytes());
        if n > 0 {
            return (n, p.comment);
        }
    }
    let n = word_len(text);
    if n == 0 {
        return (c.len_utf8(), p.ink);
    }
    if !(3..=30).contains(&n) {
        return (n, p.ink);
    }
    let color = match text[..n].to_uppercase().as_str() {
        "ERROR" | "ERR" | "FATAL" | "FTL" | "CRITICAL" | "CRIT" | "ОШИБКА" | "КРИТИЧЕСКАЯ" => {
            p.error
        }
        "WARN" | "WARNING" | "WRN" | "ПРЕДУПРЕЖДЕНИЕ" => p.number,
        "INFO" | "INF" | "NOTICE" | "ИНФО" | "ИНФОРМАЦИЯ" => p.string,
        "DEBUG" | "DBG" | "ОТЛАДКА" => p.callable,
        "TRACE" | "TRC" | "ТРАССИРОВКА" => mix(p.callable, p.error, 46),
        _ => return (n, p.ink),
    };
    // Increase contrast against the tinted preview background.
    (n, mix(color, p.ink, 28))
}

#[cfg(test)]
mod tests {
    use super::super::{highlight, Color32, FontId};
    use crate::ui::theme::{COLLECTION, THEMES};
    use eframe::egui::Rgba;

    #[test]
    fn timestamps_and_levels_preserve_unicode_and_do_not_match_parts_of_words() {
        let source = "2025-11-03T12:34:56.002Z [ERROR] Привет 🦀\r\n\
                      03.11.2025 12:34:56,321 Предупреждение\r\n\
                      12:34:56+03:00 Info ErrorCode some_debug 42 ⚠";
        let c = crate::ui::by_id("light").colors(None);
        let job = highlight(None, "log", source, &c, FontId::monospace(14.));
        assert_eq!(job.text, source);
        let marked: Vec<_> = job
            .sections
            .iter()
            .filter(|s| s.format.color != c.ink)
            .map(|s| &source[s.byte_range.clone()])
            .collect();
        assert_eq!(
            marked,
            [
                "2025-11-03T12:34:56.002Z",
                "ERROR",
                "03.11.2025 12:34:56,321",
                "Предупреждение",
                "12:34:56+03:00",
                "Info"
            ]
        );
    }

    #[test]
    fn levels_have_distinct_readable_colors_in_every_theme() {
        fn luminance(color: Color32) -> f32 {
            let c = Rgba::from(color);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
        }

        for theme in THEMES.iter().chain(COLLECTION) {
            let c = theme.colors(None);
            let job = highlight(
                None,
                "Log",
                "ERROR warn ИНФО Debug TRACE",
                &c,
                FontId::monospace(14.),
            );
            let mut seen = vec![c.ink];
            for section in job.sections.iter().step_by(2) {
                let color = section.format.color;
                assert!(!seen.contains(&color), "{}", theme.id);
                let fg = luminance(color);
                let bg = luminance(c.pale);
                let contrast = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
                assert!(contrast >= 4.5, "{} {color:?} {contrast}", theme.id);
                seen.push(color);
            }
            assert_eq!(seen.len(), 6);
        }
    }
}
