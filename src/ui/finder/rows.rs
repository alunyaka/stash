//! Paint only the visible finder rows, using the same bounded summaries as the library.
use super::*;
use crate::store::{global_search, query_tokens, tasks as task_tags};
use chrono::Local;
use regex::Regex;
use std::sync::Arc;

#[derive(Default)]
struct Highlights;

// Compile one literal matcher for the visible rows. Match the original string
// so even a change in UTF-8 width during case folding cannot shift the ranges.
impl cache::ComputerMut<&str, Option<Arc<Regex>>> for Highlights {
    fn compute(&mut self, query: &str) -> Option<Arc<Regex>> {
        let mut terms: Vec<_> = query_tokens(query)
            .filter(|s| s.len() <= 128 && !global_search::uses_sources(s))
            .take(12)
            .map(regex::escape)
            .collect();
        terms.sort_by_key(|s| std::cmp::Reverse(s.len()));
        if terms.is_empty() {
            return None;
        }
        Regex::new(&format!("(?i){}", terms.join("|")))
            .ok()
            .map(Arc::new)
    }
}

fn line(
    p: &Painter,
    area: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    mark: Color32,
    pattern: Option<&Regex>,
) -> f32 {
    let mut job = text::LayoutJob::default();
    job.wrap.max_width = area.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let plain = TextFormat::simple(font, color);
    let mut start = 0;
    if let Some(pattern) = pattern {
        for hit in pattern.find_iter(text).take(32) {
            if start < hit.start() {
                job.append(&text[start..hit.start()], 0., plain.clone());
            }
            let mut marked = plain.clone();
            marked.background = mark;
            job.append(hit.as_str(), 0., marked);
            start = hit.end();
        }
    }
    if start < text.len() {
        job.append(&text[start..], 0., plain);
    }
    let galley = p.layout_job(job);
    let size = galley.size();
    p.galley(area.left_center() - vec2(0., size.y / 2.), galley, color);
    area.left() + size.x.min(area.width())
}

pub(super) fn task(entry: &Entry) -> Option<task_tags::Task> {
    let body = &entry.body[..entry.body.floor_char_boundary(16 * 1024)];
    if entry.syntax.is_some() || !task_tags::primary(body, &entry.tags) {
        return None;
    }
    task_tags::parse(entry.id, body.lines().next()?, &[]).pop()
}

pub(super) fn date(task: &task_tags::Task) -> String {
    let today = Local::now().date_naive();
    let mut label = task_date::label(tasks::visible_due(task, today), today);
    if let Some(time) = task.time {
        label.push_str(&format!(", {}", time.format("%H:%M")));
    }
    label
}

pub(super) fn parent_title(ctx: &Context, entry: &Entry) -> String {
    if let Some(task) = task(entry) {
        return format!("Вложение к задаче «{}»", links::task_summary(&task.title));
    }
    if entry.syntax.is_some() && entry.snippet_title.trim().is_empty() {
        return "Вложение к сниппету".to_owned();
    }
    let (title, _) = markdown::cached_summary(ctx, entry);
    if title.is_empty() || entry.files.iter().any(|f| f.name == title) {
        "Файл".into()
    } else if entry.syntax.is_some() {
        format!("Вложение к сниппету «{title}»")
    } else {
        format!("Вложение к заметке «{title}»")
    }
}

pub(super) fn circle(p: &Painter, center: Pos2, color: Color32, done: bool, c: Palette) {
    if done {
        p.circle_filled(center, 10., color);
        p.text(
            center,
            Align2::CENTER_CENTER,
            icon::CHECK,
            FontId::proportional(15.),
            c.panel,
        );
    } else {
        p.circle_stroke(center, 9., Stroke::new(1.8_f32, color));
    }
}

fn tag_icon(ui: &Ui, center: Pos2, tag: &str, c: Palette) {
    if let Some(custom) = tag_icons::get(ui.ctx(), tag) {
        custom.paint(ui, center, 21., c.accent);
    } else if task_tags::builtin(tag) {
        circle(ui.painter(), center, c.gold, false, c);
    } else if stash::snippets::is_snippet(tag) {
        tag_icons::Mark::Glyph(icon::CODE).paint(ui, center, 23., tasks::priority_color(3, &c));
    } else {
        tag_icons::Mark::Glyph(icon::TAG).paint(ui, center, 21., c.accent);
    }
}

impl Finder {
    pub(super) fn row(&self, ui: &Ui, area: Rect, i: usize, thumbs: &mut Thumbnails, c: Palette) {
        let p = ui.painter();
        let center = area.left_center() + vec2(29., 0.);
        let mut text_area = area;
        text_area.min.x += 57.;
        text_area.max.x -= 13.;
        let mut code = false;
        let mut done = false;
        let mut starred = false;
        let mut meta_color = c.muted;
        let blue = tasks::priority_color(3, &c);
        let (title, subtitle, meta) = if let Some((tag, count)) = self.tags.get(i) {
            tag_icon(ui, center, tag, c);
            (format!("#{tag}"), String::new(), list::note_count(*count))
        } else {
            let Some(entry) = self.result(i) else { return };
            if let Some(file) = self.file_index(i).and_then(|idx| entry.files.get(idx)) {
                if crate::store::is_image(&file.name) {
                    let rect = Rect::from_center_size(center, Vec2::splat(34.));
                    if let Some(image) = thumbs.texture(ui.ctx(), &file.path) {
                        let size = image.size_vec2();
                        let crop = Vec2::splat(size.min_elem()) / size;
                        Image::new(&image)
                            .uv(Rect::from_center_size(pos2(0.5, 0.5), crop))
                            .corner_radius(7)
                            .paint_at(ui, rect);
                    } else {
                        list::thumbnail(ui, rect, None, c);
                    }
                } else {
                    tag_icons::Mark::Glyph(icon::FILE_TEXT).paint(ui, center, 22., c.muted);
                }
                (
                    file.name.clone(),
                    parent_title(ui.ctx(), entry),
                    attachment::size(file.size).replace('.', ","),
                )
            } else {
                starred = entry.starred;
                let (mut title, mut subtitle) = markdown::cached_summary(ui.ctx(), entry);
                let meta = if let Some(task) = task(entry) {
                    title = links::task_summary(&task.title).chars().take(128).collect();
                    done = task.done;
                    circle(p, center, tasks::priority_color(task.priority, &c), done, c);
                    let mut when = date(&task);
                    if task.due.is_some() && !done {
                        meta_color = c.red;
                        when = format!("{}  {when}", icon::CALENDAR_BLANK);
                    }
                    when
                } else if let Some(syntax) = &entry.syntax {
                    code = true;
                    meta_color = theme::mix(blue, c.ink, 14);
                    tag_icons::language(ui.ctx(), syntax, 24.).paint(ui, center, 24., blue);
                    subtitle = entry
                        .preview_body()
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .nth(usize::from(entry.snippet_title.trim().is_empty()))
                        .unwrap_or_default()
                        .chars()
                        .take(160)
                        .collect();
                    note_syntax::label(syntax).to_owned()
                } else {
                    tag_icons::Mark::Glyph(icon::NOTEPAD).paint(ui, center, 22., c.muted);
                    list::date(entry.created_at)
                        .split(',')
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                };
                if title.is_empty() {
                    title = entry
                        .files
                        .first()
                        .map_or_else(|| "Запись".into(), |f| f.name.clone());
                }
                if subtitle.is_empty() {
                    subtitle = entry
                        .tags
                        .iter()
                        .take(3)
                        .map(|s| format!("#{s}"))
                        .collect::<Vec<_>>()
                        .join("   ");
                }
                (title, subtitle, meta)
            }
        };
        let font = if code {
            bold_font(12.5)
        } else {
            FontId::proportional(13.)
        };
        let galley = p.layout_no_wrap(meta, font, meta_color);
        let pad = if code { 8. } else { 0. };
        let top_left = text_area.right_center() - vec2(galley.size().x + pad, galley.size().y / 2.);
        if code {
            p.rect_filled(
                Rect::from_min_size(top_left, galley.size()).expand2(vec2(pad, 4.)),
                6,
                theme::mix(c.panel, blue, if c.dark { 20 } else { 10 }),
            );
        }
        p.galley(top_left, galley, meta_color);
        text_area.max.x = top_left.x - pad - 12.;

        let query = self.prefix().unwrap_or(&self.query);
        type Cache = cache::FrameCache<Option<Arc<Regex>>, Highlights>;
        let pattern = ui
            .ctx()
            .memory_mut(|m| m.caches.cache::<Cache>().get(query));
        let mark = theme::mix(
            c.panel,
            Color32::from_rgb(255, 193, 62),
            if c.dark { 30 } else { 43 },
        );
        let mut heading = text_area;
        if !subtitle.is_empty() {
            heading = heading.translate(vec2(0., -11.));
        }
        if starred {
            heading.max.x -= 20.;
        }
        let right = line(
            p,
            heading,
            &title,
            bold_font(16.),
            if done { c.muted } else { c.ink },
            mark,
            pattern.as_deref(),
        );
        if starred {
            p.text(
                pos2(right + 14., heading.center().y),
                Align2::CENTER_CENTER,
                "★",
                FontId::proportional(15.),
                c.gold,
            );
        }
        if !subtitle.is_empty() {
            let font = if code {
                FontId::monospace(13.)
            } else {
                FontId::proportional(14.)
            };
            let pattern = pattern.as_deref().filter(|re| !re.is_match(&title));
            let color = if self.selected == i {
                theme::mix(c.muted, c.ink, 17)
            } else {
                c.muted
            };
            line(
                p,
                text_area.translate(vec2(0., 11.)),
                &subtitle,
                font,
                color,
                mark,
                pattern,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cache::ComputerMut;

    #[test]
    fn matches_keep_original_utf8_and_ignore_source_filters() {
        let re = Highlights
            .compute(r#"app:"Google Chrome" лог log.*"#)
            .unwrap();
        let hits: Vec<_> = re
            .find_iter("İ Google ЛОГов и log15 log.*")
            .map(|m| m.as_str())
            .collect();
        assert_eq!(hits, ["ЛОГ", "log.*"]);
        assert!(Highlights.compute("site:example.org").is_none());
    }

    #[test]
    fn file_caption_hides_task_metadata_and_unnamed_snippet_code() -> anyhow::Result<()> {
        use crate::store::Draft;
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let ctx = Context::default();
        for (body, tag, caption) in [
            (
                "- [ ] Проверить импорт @due(2026-01-03T10:00) @p1\nОписание",
                "tasks",
                "Вложение к задаче «Проверить импорт»",
            ),
            ("print('text')", "snippets/python", "Вложение к сниппету"),
            (
                "## Ротация логов",
                "работа",
                "Вложение к заметке «Ротация логов»",
            ),
        ] {
            let id = db.insert(&Draft {
                body: body.into(),
                tags: vec![tag.into()],
                ..Draft::default()
            })?;
            assert_eq!(parent_title(&ctx, &db.editor_entry(id)?), caption);
        }
        Ok(())
    }
}
