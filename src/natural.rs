//! Local, minute-precision scheduling for one task title. Ambiguous or invalid
//! expressions leave the input untouched. All dates use the caller's local day.
use crate::recurrence::Repeat;
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub title: String,
    pub due: NaiveDate,
    pub time: Option<NaiveTime>,
    pub repeat: Option<Repeat>,
    /// Disjoint UTF-8 byte ranges of the matched phrases in the original input.
    pub spans: Vec<Range<usize>>,
}

struct Word {
    key: String,
    span: Range<usize>,
}

// Match whole words only. Use source offsets, since case folding can change
// byte lengths and the remaining title may include Markdown, links and tags.
fn words(text: &str) -> Vec<Word> {
    let mut protected = crate::tags::protected(text).peekable();
    let mut end = 0;
    text.split_whitespace()
        .map(|raw| {
            let start = end + text[end..].find(raw).unwrap();
            end = start + raw.len();
            while protected.peek().is_some_and(|r| r.end <= start) {
                protected.next();
            }
            let key = if protected.peek().is_some_and(|r| r.start < end) {
                String::new()
            } else {
                raw.trim_end_matches([',', ';', ':', '.', '!', '?'])
                    .to_lowercase()
            };
            Word {
                key,
                span: start..end,
            }
        })
        .collect()
}

fn weekday(s: &str) -> Option<u8> {
    Some(match s {
        "понедельник" | "пн" => 0,
        "вторник" | "вт" => 1,
        "среда" | "среду" | "ср" => 2,
        "четверг" | "чт" => 3,
        "пятница" | "пятницу" | "пт" => 4,
        "суббота" | "субботу" | "сб" => 5,
        "воскресенье" | "вс" => 6,
        _ => return None,
    })
}

fn day_offset(s: &str, today: NaiveDate) -> Option<i64> {
    Some(match s {
        "сегодня" => 0,
        "завтра" => 1,
        "послезавтра" => 2,
        _ => (i64::from(weekday(s)?) - i64::from(today.weekday().num_days_from_monday()))
            .rem_euclid(7),
    })
}

fn month(s: &str) -> Option<u32> {
    let names = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    names.iter().position(|&m| m == s).map(|i| i as u32 + 1)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

// Only accept d.mm or d.mm.yyyy as whole tokens. In particular, "v1.13",
// "0.1.13" and "версия 1.13" should stay in the task title.
fn dotted<'a>(s: &'a str, previous: &str) -> Option<(&'a str, u32, Option<&'a str>)> {
    let (day, rest) = s.split_once('.')?;
    if matches!(
        previous,
        "версия"
            | "версии"
            | "версию"
            | "version"
            | "v"
            | "build"
            | "сборка"
            | "python"
            | "node"
            | "rust"
    ) {
        return None;
    }
    let (month, year) = match rest.split_once('.') {
        None => (rest, None),
        Some((m, y)) if digits(y) && y.len() == 4 => (m, Some(y)),
        _ => return None,
    };
    if digits(day) && day.len() <= 2 && digits(month) && month.len() == 2 {
        Some((day, month.parse().ok()?, year))
    } else {
        None
    }
}

fn calendar_day(day: &str, month: u32, year: Option<&str>, today: NaiveDate) -> Option<NaiveDate> {
    let d = day.parse().ok()?;
    if let Some(year) = year {
        return NaiveDate::from_ymd_opt(year.parse().ok()?, month, d);
    }
    // A leap day can be eight years away across a non-leap century.
    (today.year()..=today.year() + 8)
        .filter_map(|year| NaiveDate::from_ymd_opt(year, month, d))
        .find(|&date| date >= today)
}

fn after(count: i64, unit: &str, now: NaiveDateTime) -> Option<(NaiveDate, Option<NaiveTime>)> {
    if count <= 0 {
        return None;
    }
    let duration = match unit {
        "минуту" | "минуты" | "минут" | "мин" => TimeDelta::try_minutes(count)?,
        "полчаса" if count == 1 => TimeDelta::minutes(30),
        "час" | "часа" | "часов" | "ч" => TimeDelta::try_hours(count)?,
        "день" | "дня" | "дней" => {
            return Some((
                now.date().checked_add_signed(TimeDelta::try_days(count)?)?,
                None,
            ))
        }
        "неделю" | "недели" | "недель" => {
            return Some((
                now.date()
                    .checked_add_signed(TimeDelta::try_weeks(count)?)?,
                None,
            ))
        }
        _ => return None,
    };
    let when = now.checked_add_signed(duration)?;
    Some((
        when.date(),
        Some(when.time().with_second(0)?.with_nanosecond(0)?),
    ))
}

// A clock in pasted output is often indistinguishable from a deadline by
// itself. Look for an ISO timestamp, a log prefix or a shell/code expression.
fn technical_line(words: &[Word]) -> bool {
    if matches!(
        words[0].key.as_str(),
        "echo" | "printf" | "return" | "select"
    ) {
        return true;
    }
    words.iter().enumerate().any(|(i, word)| {
        let token = word.key.as_str();
        if matches!(token, "=" | ":=" | "=>" | "==" | "!=" | "//" | "&&" | "||")
            || (token.len() == 10 && NaiveDate::parse_from_str(token, "%Y-%m-%d").is_ok())
        {
            return true;
        }
        let level = token.trim_matches(['[', ']', '(', ')']);
        (i == 0 || level != token || words[i - 1].key.contains(':'))
            && matches!(
                level,
                "log"
                    | "trace"
                    | "debug"
                    | "info"
                    | "warn"
                    | "warning"
                    | "err"
                    | "error"
                    | "fatal"
                    | "critical"
            )
    })
}

// Keep compact lists such as "пн,ср,пт" in one token, so punctuation in
// unrelated text, tags and code is never rewritten by the tokenizer.
fn weekday_mask(token: &str) -> Option<u8> {
    token.split(',').try_fold(0, |mask, day| {
        let n = match day.trim_end_matches('.') {
            "понедельникам" | "понедельники" => 0,
            "вторникам" | "вторники" => 1,
            "средам" | "среды" => 2,
            "четвергам" | "четверги" => 3,
            "пятницам" | "пятницы" => 4,
            "субботам" | "субботы" => 5,
            "воскресеньям" | "воскресенья" => 6,
            name => weekday(name)?,
        };
        Some(mask | 1 << n)
    })
}

fn every(s: &str) -> bool {
    matches!(s, "каждый" | "каждую" | "каждое" | "каждые" | "каждого")
}

fn starts_rule(s: &str, next: &str, third: &str) -> bool {
    every(s)
        || matches!(s, "ежедневно" | "еженедельно" | "ежемесячно" | "ежегодно")
        || (s == "раз" && next == "в" && matches!(third, "день" | "неделю" | "месяц" | "год"))
        || (s == "по"
            && (matches!(next, "будням" | "выходным")
                || (matches!(next, "рабочим" | "будним") && third == "дням")
                || weekday_mask(next.split_once(',').map_or(next, |(first, _)| first)).is_some()))
}

// Once an explicit repetition starts, failure must reject the entire schedule.
// Silently falling back to a one-off reminder would lose future occurrences.
fn rule(words: &[Word], today: NaiveDate) -> Option<(Repeat, usize)> {
    let at = |i: usize| words.get(i).map_or("", |w| w.key.as_str());
    let prefix = match at(0) {
        "по" => 1,
        "раз" => 2, // раз в неделю
        s if every(s) => 1,
        _ => 0,
    };
    let unit = at(prefix);
    let mut end = prefix + 1;
    let repeat = match unit {
        "день" | "ежедневно" if at(end) == "кроме" && at(end + 1) == "выходных" =>
        {
            end += 2;
            Repeat::Weekly(31)
        }
        "день" | "ежедневно" => Repeat::Weekly(127),
        "будни" | "будням" => Repeat::Weekly(31),
        "выходные" | "выходным" => {
            end += usize::from(matches!(at(end), "дни" | "дням"));
            Repeat::Weekly(96)
        }
        "будний" | "рабочий" | "выходной" | "рабочим" | "будним"
            if matches!(at(end), "день" | "дням") =>
        {
            end += 1;
            Repeat::Weekly(if unit == "выходной" { 96 } else { 31 })
        }
        "месяц" | "ежемесячно" => {
            let number = at(end);
            let day = if digits(number) || number.ends_with("-го") {
                let day: u32 = number.trim_end_matches("-го").parse().ok()?;
                if !(1..=31).contains(&day) {
                    return None;
                }
                end += 1;
                if at(end) == "числа" {
                    end += 1;
                }
                day
            } else {
                today.day()
            };
            Repeat::Monthly(day)
        }
        "год" | "ежегодно" => {
            let (m, d) = if digits(at(end)) {
                let date = (month(at(end + 1))?, at(end).parse().ok()?);
                end += 2;
                date
            } else if let Some((day, m, None)) = dotted(at(end), "") {
                end += 1;
                (m, day.parse().ok()?)
            } else {
                (today.month(), today.day())
            };
            NaiveDate::from_ymd_opt(2000, m, d)?;
            Repeat::Yearly(m, d)
        }
        _ => {
            if matches!(unit, "неделю" | "еженедельно") {
                let day = end + usize::from(matches!(at(end), "в" | "во" | "по"));
                if weekday_mask(at(day)).is_none() {
                    return Some((
                        Repeat::Weekly(1 << today.weekday().num_days_from_monday()),
                        end,
                    ));
                }
                end = day;
            } else {
                end = prefix;
            }
            let mut days = weekday_mask(at(end))?;
            end += 1;
            loop {
                let conjunction = at(end) == "и";
                let mut next = end + usize::from(conjunction);
                if every(at(next)) || at(next) == "по" {
                    next += 1;
                }
                let Some(mask) = weekday_mask(at(next)) else {
                    if conjunction {
                        return None;
                    }
                    break;
                };
                days |= mask;
                end = next + 1;
            }
            Repeat::Weekly(days)
        }
    };
    if at(end) == "кроме" {
        return None;
    }
    Some((repeat, end))
}

/// Russian dates and times may precede, follow or interrupt the title.
/// A bare clock time refers to its next occurrence, not a time already past.
pub fn parse(text: &str, now: NaiveDateTime) -> Option<Parsed> {
    let parsed = preview(text, now)?;
    // Tags remain in Markdown but the task list strips them from its title.
    if parsed.title.is_empty()
        || (parsed.title.starts_with('#')
            && crate::tags::rewrite(&parsed.title, |_| Some(String::new()))
                .trim()
                .is_empty())
    {
        return None;
    }
    Some(parsed)
}

/// A draft may contain just the schedule while the user is still typing.
pub fn preview(text: &str, now: NaiveDateTime) -> Option<Parsed> {
    let offset = text.len() - text.trim_start().len();
    let text = text.trim();
    if text.contains(['\n', '\r']) {
        return None;
    }
    let words = words(text);
    let at = |i: usize| words.get(i).map_or("", |w| w.key.as_str());
    let today = now.date();
    let mut repeat = None;
    let mut due = None;
    let mut time = None;
    let mut numeric_only = true;
    let mut remove: Vec<Range<usize>> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let start = i;
        let previous = if start == 0 { "" } else { at(start - 1) };
        if matches!(at(i), "в" | "во" | "к" | "на" | "до") {
            i += 1;
        }
        let s = at(i);
        let next = at(i + 1);
        let mut len = 1;
        let mut day = None;
        let mut clock = None;
        if starts_rule(s, next, at(i + 2)) {
            let (rule, length) = rule(&words[i..], today)?;
            if repeat.replace(rule).is_some() {
                return None;
            }
            len = length;
        } else if digits(s) && at(i + 2) == "каждого" {
            let day = s.parse().ok()?;
            let rule = match at(i + 3) {
                "месяца" if next == "числа" => Repeat::Monthly(day),
                "года" => Repeat::Yearly(month(next)?, day),
                _ => return None,
            };
            if repeat.replace(rule).is_some() {
                return None;
            }
            len = 4;
        } else if s == "через" {
            let count = if digits(next) {
                len = 3;
                next.parse().ok()?
            } else {
                len = 2;
                1
            };
            let Some(result) = after(count, at(i + len - 1), now) else {
                i = start + 1;
                continue;
            };
            day = Some(result.0);
            clock = result.1;
        } else if let Some(days) = day_offset(s, today) {
            day = Some(today.checked_add_signed(TimeDelta::days(days))?);
        } else if digits(s) && s.len() <= 2 && month(next).is_some() {
            let year = at(i + 2);
            let explicit = digits(year) && year.len() == 4;
            len = if explicit { 3 } else { 2 };
            day = Some(calendar_day(
                s,
                month(next)?,
                explicit.then_some(year),
                today,
            )?);
        } else if let Some((d, m, y)) = dotted(s, previous) {
            day = Some(calendar_day(d, m, y, today)?);
        } else {
            let parts = s.split_once(':').filter(|(h, m)| digits(h) && digits(m));
            let (h, m) = if let Some(pair) = parts {
                pair
            } else if matches!(at(start), "в" | "во" | "к" | "на")
                && digits(s)
                && s.len() <= 2
                && !matches!(
                    next,
                    "раз"
                        | "раза"
                        | "дней"
                        | "минут"
                        | "минуты"
                        | "мин"
                        | "км"
                        | "м"
                        | "кг"
                        | "лет"
                )
            {
                (s, "00")
            } else {
                if s.split_once(':').is_some_and(|(h, _)| digits(h)) {
                    return None;
                }
                i = start + 1;
                continue;
            };
            if h.len() > 2 || m.len() != 2 {
                return None;
            }
            let mut hour: u32 = h.parse().ok()?;
            if matches!(next, "час" | "часа" | "часов") {
                len += 1;
            }
            let suffix = at(i + len);
            if matches!(suffix, "утра" | "дня" | "вечера" | "ночи") && (1..=12).contains(&hour)
            {
                hour = hour % 12
                    + if matches!(suffix, "дня" | "вечера") {
                        12
                    } else {
                        0
                    };
                len += 1;
            }
            clock = Some(NaiveTime::from_hms_opt(hour, m.parse().ok()?, 0)?);
        }

        if let Some(date) = day {
            if due.replace(date).is_some() {
                return None;
            }
        }
        if let Some(value) = clock {
            if time.replace(value).is_some() {
                return None;
            }
        }
        // Explicit phrases like "в 10:00" and "завтра 10:00" convey intent
        // even if the task title itself mentions a log level or a command.
        numeric_only &= start == i && len == 1 && s.contains([':', '.']);
        i += len;
        if let Some(previous) = remove.last_mut().filter(|r| r.end == start) {
            previous.end = i;
        } else {
            remove.push(start..i);
        }
    }
    if (time.is_some() && numeric_only || repeat.is_some()) && technical_line(&words) {
        return None;
    }
    let due = match (repeat, due) {
        (Some(_), Some(_)) => return None,
        (Some(rule), None) => rule.first(now, time)?,
        (None, Some(date)) => date,
        (None, None) if time? <= now.time() => today.succ_opt()?,
        (None, None) => today,
    };
    if !(1..=9999).contains(&due.year()) {
        return None;
    }
    let title = remaining_title(text, &words, &remove);
    let spans = remove
        .into_iter()
        .map(|r| {
            let start = words[r.start].span.start;
            let end = words[r.end - 1].span.end;
            let matched = text[start..end].trim_end_matches([',', ';', ':', '.', '!', '?']);
            offset + start..offset + start + matched.len()
        })
        .collect();
    Some(Parsed {
        title,
        due,
        time,
        repeat,
        spans,
    })
}

fn remaining_title(text: &str, words: &[Word], remove: &[Range<usize>]) -> String {
    let mut title = String::new();
    let mut previous = None;
    for (index, word) in words.iter().enumerate() {
        if remove.iter().any(|r| r.contains(&index)) {
            continue;
        }
        if title.is_empty() && index > 0 && matches!(word.key.as_str(), "—" | "–" | "-") {
            continue;
        }
        if let Some(end) = previous {
            let gap = &text[end..word.span.start];
            if gap.trim().is_empty() {
                title.push_str(gap);
            } else {
                title.push(' ');
            }
        }
        title.push_str(&text[word.span.clone()]);
        previous = Some(word.span.end);
    }
    if previous != Some(text.len()) {
        title.truncate(
            title
                .trim_end_matches([',', ';', ':', '—', '–'])
                .trim_end()
                .len(),
        );
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
    }

    fn assert_schedule(input: &str, title: &str, expected: &str) {
        let now = at("2026-04-22 11:15"); // Wednesday
        let parsed = parse(input, now).unwrap_or_else(|| panic!("Not recognized: {input}"));
        let expected = at(expected);
        assert_eq!(parsed.title, title);
        assert_eq!(parsed.due, expected.date());
        assert_eq!(parsed.time, Some(expected.time()));
    }

    #[test]
    fn dates_in_wikilinks_are_part_of_the_title_only() {
        let title = "Обсудить [[Встреча завтра в 10:00 с командой]]";
        assert!(parse(title, at("2026-04-22 11:15")).is_none());
        assert_schedule(
            &format!("сегодня в 16:00 {title}"),
            title,
            "2026-04-22 16:00",
        );
    }

    #[test]
    fn russian_reminders_accept_different_word_orders_and_preserve_the_title() {
        let title = "созвон с коллегой";
        for input in [
            "завтра в 10:00 созвон с коллегой",
            "созвон с коллегой Завтра в 10",
            "созвон завтра с коллегой в 10:00",
            "в 10:00 ЗАВТРА — созвон с коллегой",
        ] {
            assert_schedule(input, title, "2026-04-23 10:00");
        }
        assert_schedule("Звонок в пятницу в 09:30", "Звонок", "2026-04-24 09:30");
        assert_schedule("пн 13:15 Сверить API", "Сверить API", "2026-04-27 13:15");
        assert_schedule("Встреча, 15 мая в 9", "Встреча", "2026-05-15 09:00");
        assert_schedule(
            "13.05 Оплатить счёт в 11",
            "Оплатить счёт",
            "2026-05-13 11:00",
        );
    }

    #[test]
    fn weekdays_are_one_rule_and_keep_the_original_title() {
        let now = at("2026-04-22 11:15"); // Wednesday
        let phrase = "каждый понедельник среду и пятницу в 16:30";
        let title = "Статус по проекту";
        let text = format!("{phrase} {title}");
        let parsed = parse(&text, now).unwrap();
        assert_eq!(parsed.title, title);
        assert_eq!(
            parsed.due.and_time(parsed.time.unwrap()),
            at("2026-04-22 16:30")
        );
        assert_eq!(parsed.repeat, Some(Repeat::Weekly(0b10101)));
        assert_eq!(parsed.spans.len(), 1);
        assert_eq!(parsed.spans[0], 0..phrase.len());
        for days in [
            "каждый понедельник, среду и пятницу",
            "каждый понедельник, каждую среду и каждую пятницу",
            "по понедельникам, средам и пятницам",
            "каждую неделю по понедельникам и средам, пятницам",
            "Еженедельно в ПН, СР, ПТ",
            "по пн,ср,пт",
            "каждый пн., ср. и пт.",
        ] {
            let text = format!("{title} #работа {days} в 10:00");
            let parsed = parse(&text, now).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(parsed.title, format!("{title} #работа"), "{text}");
            assert_eq!(parsed.repeat, Some(Repeat::Weekly(0b10101)), "{text}");
            assert_eq!(
                parsed.due.and_time(parsed.time.unwrap()),
                at("2026-04-24 10:00")
            );
            assert_eq!(parsed.spans.len(), 1);
            assert_eq!(&text[parsed.spans[0].clone()], format!("{days} в 10:00"));
        }
    }

    #[test]
    fn exact_highlight_ranges_cover_the_schedule_but_never_the_title() {
        let now = at("2026-04-22 11:15");
        for (text, title, parts) in [
            (
                "  В 10:00 обсудить 📌 #тема по пятницам  ",
                "обсудить 📌 #тема",
                vec!["В 10:00", "по пятницам"],
            ),
            (
                "  ЗАВТРА   в 10:00, встреча",
                "встреча",
                vec!["ЗАВТРА   в 10:00"],
            ),
            (
                "Звонок завтра с коллегой в 10:00",
                "Звонок с коллегой",
                vec!["завтра", "в 10:00"],
            ),
            (
                "Перепроверить `завтра` #встреча через 15 минут",
                "Перепроверить `завтра` #встреча",
                vec!["через 15 минут"],
            ),
        ] {
            let parsed = parse(text, now).unwrap();
            assert_eq!(parsed.title, title);
            assert_eq!(
                parsed
                    .spans
                    .into_iter()
                    .map(|r| &text[r])
                    .collect::<Vec<_>>(),
                parts
            );
        }
        for phrase in ["каждую пятницу в 16:30", "завтра", "в 10:00"] {
            let draft = preview(phrase, now).unwrap();
            assert!(draft.title.is_empty());
            assert_eq!(&phrase[draft.spans[0].clone()], phrase);
            assert!(parse(phrase, now).is_none());
        }
    }

    #[test]
    fn recurring_calendar_shortcuts_and_anchor_days() {
        let now = at("2026-04-22 11:15");
        for (rule, expected) in [
            ("каждый день", Repeat::Weekly(127)),
            ("ежедневно", Repeat::Weekly(127)),
            ("каждый рабочий день", Repeat::Weekly(31)),
            ("по рабочим дням", Repeat::Weekly(31)),
            ("каждый день кроме выходных", Repeat::Weekly(31)),
            ("по будням", Repeat::Weekly(31)),
            ("по выходным", Repeat::Weekly(96)),
            ("каждую неделю", Repeat::Weekly(4)),
            ("раз в неделю", Repeat::Weekly(4)),
            ("каждую среду", Repeat::Weekly(4)),
            ("каждый месяц 31 числа", Repeat::Monthly(31)),
            ("ежемесячно 1-го", Repeat::Monthly(1)),
            ("15 числа каждого месяца", Repeat::Monthly(15)),
            ("12 июня каждого года", Repeat::Yearly(6, 12)),
            ("каждый месяц", Repeat::Monthly(22)),
            ("каждый год", Repeat::Yearly(4, 22)),
            ("ежегодно 1 января", Repeat::Yearly(1, 1)),
            ("каждый год 29.02", Repeat::Yearly(2, 29)),
        ] {
            let parsed =
                parse(&format!("Проверить {rule}"), now).unwrap_or_else(|| panic!("{rule}"));
            assert_eq!(parsed.title, "Проверить");
            assert_eq!(parsed.repeat, Some(expected), "{rule}");
            assert_eq!(parsed.time, None);
            assert_eq!(parsed.due, expected.on_or_after(now.date()).unwrap());
        }
    }

    #[test]
    fn ambiguous_rules_do_not_become_partial_or_one_off_reminders() {
        let now = at("2026-04-22 11:15");
        for text in [
            "каждые две недели в 10:00 написать коллеге",
            "каждый понедельник и в 10:00 отчёт",
            "каждый день по вторникам в 10:00 отчёт",
            "по пн,опечатка,пт в 10:00 отчёт",
            "каждый день кроме пятниц в 10:00 отчёт",
            "завтра каждый понедельник в 10:00 отчёт",
            "каждый месяц 0 числа в 10:00 отчёт",
            "ежемесячно 32 числа в 10:00 отчёт",
            "каждый год 31 апреля в 10:00 отчёт",
            "каждую среду в 99:00 отчёт",
            "по пятницам в 10:мм отчёт",
            "каждую пятницу в 10:00 #без-названия",
            "`каждый понедельник в 10:00` шаблон",
            "[по пятницам в 10:00](https://site.test) шаблон",
            "echo каждый день в 10:00",
        ] {
            assert_eq!(parse(text, now), None, "{text}");
        }
    }

    #[test]
    fn clock_only_rolls_forward_and_relative_durations_cross_midnight() {
        assert_schedule("Звонок 10:00", "Звонок", "2026-04-23 10:00");
        assert_schedule("Сегодня в 10 Звонок", "Звонок", "2026-04-22 10:00");
        assert_schedule("13:00 чай", "чай", "2026-04-22 13:00");
        assert_schedule("Ужин в 6 вечера", "Ужин", "2026-04-22 18:00");
        assert_schedule("Обед в 3 дня", "Обед", "2026-04-22 15:00");
        assert_schedule("в 7 часов утра на поезд", "на поезд", "2026-04-23 07:00");
        assert_schedule("через час обед", "обед", "2026-04-22 12:15");
        assert_schedule("Отдых через 10 минут", "Отдых", "2026-04-22 11:25");
        let p = parse("Через 10 мин Проверить логи", at("2026-12-31 23:56")).unwrap();
        assert_eq!(p.due.and_time(p.time.unwrap()), at("2027-01-01 00:06"));
    }

    #[test]
    fn date_without_time_never_invents_a_clock_time() {
        let now = at("2026-04-22 11:15");
        for (text, expected) in [
            ("План на послезавтра", "2026-04-24"),
            ("План 01.01", "2027-01-01"),
            ("План 01.01.2029", "2029-01-01"),
            ("План 29 февраля", "2028-02-29"),
            ("План 28 апреля 2027", "2027-04-28"),
        ] {
            let p = parse(text, now).unwrap();
            assert_eq!(p.title, "План");
            assert_eq!(p.due.to_string(), expected);
            assert!(p.time.is_none());
        }
    }

    #[test]
    fn log_lines_and_unquoted_code_do_not_become_reminders() {
        let now = at("2026-04-22 11:15");
        for line in [
            "2026-03-26 10:00:15 ERROR abc",
            "[10:00] log",
            "version 3.11",
            "start 10:00 log",
            "2026-03-26 10:00 соединение закрыто",
            "26.03.2026 10:00 WARN connection timeout",
            "[INFO] worker 10:00 online",
            "10:00 [DEBUG] user=42",
            "const start = 10:00;",
            "echo 10:00",
        ] {
            assert_eq!(parse(line, now), None, "{line}");
        }
    }

    #[test]
    fn task_titles_can_still_refer_to_logs_and_code() {
        for (text, title) in [
            ("10:00 проверить лог", "проверить лог"),
            ("10:00 Team sync", "Team sync"),
            ("Проверить ERROR 10:00", "Проверить ERROR"),
            ("Проверить log в 10:00", "Проверить log"),
            ("завтра 10:00 DEBUG сервиса", "DEBUG сервиса"),
            ("завтра в 10:00 echo 10", "echo 10"),
        ] {
            assert_schedule(text, title, "2026-04-23 10:00");
        }
        assert_schedule("13.05 10:00 Релиз", "Релиз", "2026-05-13 10:00");
    }

    #[test]
    fn invalid_or_ambiguous_clocks_dates_and_non_tasks_are_not_guessed() {
        let now = at("2026-04-22 11:15");
        for text in [
            "",
            "Завтра в 10:00",
            "Завтра в 10:00 #без-названия #план",
            "завтра сегодня обед",
            "в 12:30 и 15:00 обсуждение",
            "встреча 31 апреля",
            "заказ 29.02.2027",
            "завтра в 25:00 созвон",
            "25:61 обед",
            "Данные 0.1.13",
            "версия 12.02",
            "Работает в 10 раз быстрее",
            "Обсудить 13.05.0000",
            "Установить Python 3.11",
            "#завтра коллеге",
            "`завтра в 10:00` код",
            "[завтра в 10:00](https://site.test)",
            "https://example.test/13.05",
            "Обсудить сегодня\nв 13:00",
        ] {
            assert_eq!(parse(text, now), None, "{text}");
        }
        let title = "Сверить  #завтра \u{1F4D1} 0.1.13 `в 9:15` https://s.test/13.05";
        assert_schedule(&format!("завтра в 10 {title}"), title, "2026-04-23 10:00");
    }
}
