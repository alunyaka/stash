use super::{is_image, sources::SourceFilter, split_sources, Target};
use crate::store::tasks::Task;
use anyhow::{bail, ensure, Context, Result};
use chrono::{Days, NaiveDate, NaiveDateTime};

pub const QUERY_LIMIT: usize = 1024;

/// Multiple types are alternatives. All other predicates narrow the set.
#[derive(Default, Debug)]
pub(super) struct Query {
    kinds: Vec<Kind>,
    pub sources: SourceFilter,
    pub terms: Vec<String>,
    pub tags: Vec<String>,
    pub starred: bool,
    pub pinned: bool,
    pub untagged: bool,
    pub broken: bool,
    pub after: Option<NaiveDate>,
    pub before: Option<NaiveDate>,
    lang: Option<String>,
    ext: Option<String>,
    done: Option<bool>,
    overdue: bool,
    backlog: bool,
    due: Option<NaiveDate>,
}

#[derive(Debug)]
enum Kind {
    Note,
    Task,
    Snippet,
    File,
    Image,
}

fn day(value: &str, today: NaiveDate) -> Result<NaiveDate> {
    match value {
        "today" | "сегодня" => return Ok(today),
        "yesterday" | "вчера" => return today.pred_opt().context("Дата вне диапазона"),
        "tomorrow" | "завтра" => return today.succ_opt().context("Дата вне диапазона"),
        _ => {}
    }
    if let Some(days) = value.strip_suffix('d').and_then(|s| s.parse::<u32>().ok()) {
        // "after:7d" includes today and six preceding calendar days.
        if days > 0 {
            return today
                .checked_sub_days(Days::new(u64::from(days - 1)))
                .context("Дата вне диапазона");
        }
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .with_context(|| format!("Дата «{value}» не распознана. Пример 2026-03-01, today или 7d"))
}

impl Query {
    pub fn parse(raw: &str, today: NaiveDate) -> Result<Self> {
        ensure!(raw.chars().count() <= QUERY_LIMIT, "Слишком длинный запрос");
        let (raw, sources) = split_sources(raw)?;
        let mut query = Query {
            sources,
            ..Query::default()
        };
        let lower = raw.to_lowercase();
        let mut quoted = false;
        for chunk in lower.split('"') {
            if quoted {
                if !chunk.trim().is_empty() {
                    query.terms.push(chunk.trim().to_owned());
                }
            } else {
                for part in chunk.split_whitespace() {
                    query.token(part, today)?;
                }
            }
            quoted = !quoted;
        }
        ensure!(
            query.terms.len() + query.tags.len() + query.sources.len() <= 32,
            "Слишком много слов, тегов и источников. Максимум 32"
        );
        Ok(query)
    }

    fn token(&mut self, word: &str, today: NaiveDate) -> Result<()> {
        match word {
            "*" => return Ok(()),
            "overdue" | "is:overdue" | "due:overdue" => self.overdue = true,
            "is:starred" | "is:important" => self.starred = true,
            "is:pinned" => self.pinned = true,
            "no:tags" | "is:untagged" => self.untagged = true,
            "is:broken" | "has:broken" => self.broken = true,
            "is:done" => self.done = Some(true),
            "is:open" => self.done = Some(false),
            "no:date" | "no:due" => self.backlog = true,
            _ => {
                let (name, value) = word.split_once(':').unwrap_or_default();
                match name {
                    "type" => self.kinds.push(match value {
                        "note" | "notes" | "заметка" => Kind::Note,
                        "task" | "tasks" | "задача" => Kind::Task,
                        "snippet" | "snippets" | "сниппет" => Kind::Snippet,
                        "file" | "files" | "файл" => Kind::File,
                        "image" | "images" | "изображение" => Kind::Image,
                        _ => bail!("Укажите тип note, task, snippet, file или image"),
                    }),
                    "ext" => {
                        let ext = value.trim_start_matches('.');
                        ensure!(
                            !ext.is_empty(),
                            "Укажите расширение файла, например ext:log"
                        );
                        self.ext = Some(ext.to_owned());
                    }
                    "lang" => {
                        ensure!(!value.is_empty(), "Укажите язык, например lang:yara");
                        self.lang = Some(
                            match value {
                                "py" => "python",
                                "yar" => "yara",
                                "rs" => "rust",
                                "javascript" => "js",
                                "typescript" => "ts",
                                "c++" => "cpp",
                                "c#" => "csharp",
                                "ps1" => "powershell",
                                "sh" => "bash",
                                _ => value,
                            }
                            .to_owned(),
                        );
                    }
                    "after" | "from" => self.after = Some(day(value, today)?),
                    "before" => self.before = Some(day(value, today)?),
                    "date" => {
                        let day = day(value, today)?;
                        self.after = Some(day);
                        self.before = day.succ_opt();
                    }
                    "due" => self.due = Some(day(value, today)?),
                    "tag" => self.tags.push(value.trim_start_matches('#').to_owned()),
                    _ if word.starts_with('#') && word != "#" => {
                        self.tags.push(word[1..].trim_end_matches('/').to_owned())
                    }
                    // Keep URLs, log timestamps, and drive letters literal.
                    _ => self.terms.push(word.to_owned()),
                }
            }
        }
        Ok(())
    }

    pub fn matches_kind(&self, target: Target, name: Option<&str>) -> bool {
        if self.ext.is_some() && !matches!(target, Target::File(..))
            || self.pinned && matches!(target, Target::File(..))
            || self.lang.is_some() && !matches!(target, Target::Snippet(_))
            || (self.overdue || self.backlog || self.done.is_some() || self.due.is_some())
                && !matches!(target, Target::Task(..))
        {
            return false;
        }
        self.kinds.is_empty()
            || self.kinds.iter().any(|kind| match kind {
                Kind::Note => matches!(target, Target::Note(_)),
                Kind::Snippet => matches!(target, Target::Snippet(_)),
                Kind::Task => matches!(target, Target::Task(..)),
                Kind::File => matches!(target, Target::File(..)),
                Kind::Image => matches!(target, Target::File(..)) && name.is_none_or(is_image),
            })
    }

    pub fn matches_lang(&self, lang: &str) -> bool {
        self.lang.as_ref().is_none_or(|l| l == lang)
    }

    pub fn matches_filename(&self, name: &str) -> bool {
        self.ext
            .as_ref()
            .is_none_or(|e| super::file_format(name).to_lowercase() == *e)
    }

    pub fn matches_task(&self, task: &Task, now: NaiveDateTime) -> bool {
        let current = task.due.map(|date| {
            task.repeat
                .filter(|_| !task.done)
                .and_then(|r| r.latest(date, now.date()))
                .unwrap_or(date)
        });
        self.done.is_none_or(|done| task.done == done)
            && self.due.is_none_or(|day| current == Some(day))
            && (!self.backlog || task.due.is_none())
            && (!self.overdue
                || !task.done
                    && task.deadline.map_or_else(
                        || {
                            current.is_some_and(|date| {
                                date < now.date()
                                    || date == now.date()
                                        && task.time.is_some_and(|t| t < now.time())
                            })
                        },
                        |deadline| deadline < now.date(),
                    ))
    }

    pub fn matches_tags(&self, tags: &[String], task: bool) -> bool {
        (!self.untagged || tags.iter().all(|s| crate::tags::builtin(s)))
            && self.tags.iter().all(|wanted| {
                (task && crate::store::tasks::builtin(wanted))
                    || tags.iter().any(|tag| {
                        let tag = tag.to_lowercase();
                        tag == *wanted
                            || tag
                                .strip_prefix(wanted)
                                .is_some_and(|rest| rest.starts_with('/'))
                    })
            })
    }
}
