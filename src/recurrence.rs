//! Calendar recurrences use local dates. Keep the requested day in the rule:
//! a February occurrence of a task on the 31st must not make March drift.
use chrono::{Datelike, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use std::{fmt, str::FromStr};

const DAYS: [&str; 7] = ["mo", "tu", "we", "th", "fr", "sa", "su"];
pub const DAY_NAMES: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    /// Monday is the least significant bit.
    Weekly(u8),
    Monthly(u32),
    Yearly(u32, u32),
}

fn in_month(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    if !(1..=31).contains(&day) {
        return None;
    }
    let last = NaiveDate::from_ymd_opt(year, month, 1)?
        .checked_add_months(Months::new(1))?
        .pred_opt()?;
    last.with_day(day.min(last.day()))
}

impl Repeat {
    pub fn label(self) -> String {
        match self {
            Self::Weekly(127) => "Каждый день".into(),
            Self::Weekly(31) => "По будням".into(),
            Self::Weekly(96) => "По выходным".into(),
            Self::Weekly(mask) => DAY_NAMES
                .iter()
                .enumerate()
                .filter_map(|(i, name)| (mask & (1 << i) != 0).then_some(*name))
                .collect::<Vec<_>>()
                .join(", "),
            Self::Monthly(day) => format!("Ежемесячно, {day}-го"),
            Self::Yearly(m, d) => format!("Ежегодно, {d:02}.{m:02}"),
        }
    }

    /// Nearest occurrence in the given direction, including the reference day.
    /// No iteration over missed months or years even after a long absence.
    fn nearest(self, day: NaiveDate, forward: bool) -> Option<NaiveDate> {
        let result = match self {
            Self::Weekly(mask) => {
                if !(1..=127).contains(&mask) {
                    return None;
                }
                (0..7)
                    .filter_map(|n| {
                        day.checked_add_signed(TimeDelta::days(if forward { n } else { -n }))
                    })
                    .find(|candidate| {
                        mask & (1 << candidate.weekday().num_days_from_monday()) != 0
                    })?
            }
            Self::Monthly(d) => {
                let current = in_month(day.year(), day.month(), d)?;
                if current == day || (current > day) == forward {
                    current
                } else {
                    let adjacent = if forward {
                        day.checked_add_months(Months::new(1))?
                    } else {
                        day.checked_sub_months(Months::new(1))?
                    };
                    in_month(adjacent.year(), adjacent.month(), d)?
                }
            }
            Self::Yearly(m, d) => {
                NaiveDate::from_ymd_opt(2000, m, d)?;
                let current = in_month(day.year(), m, d)?;
                if current == day || (current > day) == forward {
                    current
                } else {
                    in_month(day.year() + if forward { 1 } else { -1 }, m, d)?
                }
            }
        };
        (1..=9999).contains(&result.year()).then_some(result)
    }

    pub fn matches(self, day: NaiveDate) -> bool {
        self.on_or_after(day) == Some(day)
    }

    pub fn on_or_after(self, day: NaiveDate) -> Option<NaiveDate> {
        self.nearest(day, true)
    }

    pub fn after(self, day: NaiveDate) -> Option<NaiveDate> {
        self.on_or_after(day.succ_opt()?)
    }

    pub fn first(self, now: NaiveDateTime, time: Option<NaiveTime>) -> Option<NaiveDate> {
        if time.is_some_and(|t| t < now.time()) {
            self.after(now.date())
        } else {
            self.on_or_after(now.date())
        }
    }

    pub fn latest(self, anchor: NaiveDate, today: NaiveDate) -> Option<NaiveDate> {
        if today < anchor {
            return None;
        }
        self.nearest(today, false).filter(|date| *date >= anchor)
    }
}

impl fmt::Display for Repeat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Weekly(mask) => {
                let mut separator = "";
                for (i, key) in DAYS.iter().enumerate() {
                    if mask & (1 << i) != 0 {
                        write!(f, "{separator}{key}")?;
                        separator = ",";
                    }
                }
                Ok(())
            }
            Self::Monthly(d) => write!(f, "monthly:{d}"),
            Self::Yearly(m, d) => write!(f, "yearly:{m:02}-{d:02}"),
        }
    }
}

impl FromStr for Repeat {
    type Err = &'static str;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "Неверное правило повтора";
        if let Some(value) = text.strip_prefix("monthly:") {
            let d = value.parse::<u32>().map_err(|_| INVALID)?;
            return (1..=31)
                .contains(&d)
                .then_some(Self::Monthly(d))
                .ok_or(INVALID);
        }
        if let Some(value) = text.strip_prefix("yearly:") {
            let (m, d) = value.split_once('-').ok_or(INVALID)?;
            let m = m.parse().map_err(|_| INVALID)?;
            let d = d.parse().map_err(|_| INVALID)?;
            return NaiveDate::from_ymd_opt(2000, m, d)
                .map(|_| Self::Yearly(m, d))
                .ok_or(INVALID);
        }
        let mut mask = 0;
        for code in text.split(',') {
            let bit = 1 << DAYS.iter().position(|&s| s == code).ok_or(INVALID)?;
            if mask & bit != 0 {
                return Err(INVALID);
            }
            mask |= bit;
        }
        Ok(Self::Weekly(mask))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn date(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn weekly_first_occurrence_and_skips_respect_local_clock_and_anchor() {
        let r = Repeat::Weekly(0b10101);
        let mon = date("2026-12-28");
        let time = NaiveTime::from_hms_opt(16, 30, 0);
        let day = mon.and_hms_opt(16, 0, 0).unwrap();
        assert_eq!(r.first(day, time), Some(mon));
        assert_eq!(
            r.first(day + TimeDelta::hours(1), time),
            Some(date("2026-12-30"))
        );
        assert_eq!(r.first(day + TimeDelta::hours(1), None), Some(mon));
        assert_eq!(r.after(date("2026-12-30")), Some(date("2027-01-01")));
        assert_eq!(r.latest(mon, date("2027-01-03")), Some(date("2027-01-01")));
        assert_eq!(r.after(date("2027-01-01")), Some(date("2027-01-04")));
        assert_eq!(r.latest(mon, date("2026-12-24")), None);
        assert_eq!(r.to_string(), "mo,we,fr");
        assert_eq!(r.label(), "Пн, Ср, Пт");
        for bits in 1..=127 {
            let rule = Repeat::Weekly(bits);
            assert_eq!(rule.to_string().parse(), Ok(rule));
            for n in 0..7 {
                let d = mon + TimeDelta::days(n);
                let next = rule.after(d).unwrap();
                assert!(next > d && next <= d + TimeDelta::days(7));
                assert_eq!(rule.latest(mon, next), Some(next));
                assert!(rule.matches(next));
            }
        }
    }

    #[test]
    fn short_months_clamp_without_changing_the_anchor_day() {
        let rule = Repeat::Monthly(31);
        let jan = date("2028-01-31");
        let feb = rule.after(jan).unwrap();
        assert_eq!(feb, date("2028-02-29"));
        assert_eq!(rule.after(feb), Some(date("2028-03-31")));
        assert_eq!(rule.latest(jan, date("2028-03-24")), Some(feb));
        let yearly = Repeat::Yearly(2, 29);
        assert_eq!(yearly.after(feb), Some(date("2029-02-28")));
        assert_eq!(yearly.after(date("2031-02-28")), Some(date("2032-02-29")));
        assert_eq!(
            yearly.latest(feb, date("2032-02-28")),
            Some(date("2031-02-28"))
        );
        for rule in [rule, yearly] {
            assert_eq!(rule.to_string().parse(), Ok(rule));
            assert_eq!(rule.after(date("9999-12-31")), None);
        }
        for invalid in [
            "",
            "mo,",
            "mo,mo",
            "su,mon",
            "monthly:0",
            "monthly:32",
            "yearly:02-30",
            "yearly:04-31",
        ] {
            assert!(invalid.parse::<Repeat>().is_err(), "{invalid}");
        }
    }
}
