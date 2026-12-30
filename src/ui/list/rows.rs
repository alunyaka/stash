use super::*;
use crate::store::tasks::{self as task_tags, Task};

pub(super) struct RowState {
    pub(super) dense: bool,
    pub(super) current: bool,
    pub(super) checked: Option<bool>,
    pub(super) dragging: bool,
    pub(super) divider: bool,
}

/// Heights vary with images, density and text wrapping. Rebuild offsets only
/// when results or geometry change. Offscreen rows need no egui widgets.
#[derive(Default)]
pub(crate) struct RowLayout {
    width: f32,
    dense: bool,
    offsets: Vec<f32>,
}

impl RowLayout {
    pub(super) fn visible(
        &mut self,
        ui: &mut Ui,
        items: &[Entry],
        dense: bool,
        reveal: Option<usize>,
    ) -> (std::ops::Range<usize>, f32) {
        let width = ui.available_width();
        if self.width != width || self.dense != dense || self.offsets.len() != items.len() + 1 {
            self.width = width;
            self.dense = dense;
            self.offsets.clear();
            let mut y = 0.;
            self.offsets.push(y);
            for item in items {
                y += height(item, width, dense);
                self.offsets.push(y);
            }
        }
        let top = ui.cursor().top();
        let clip = ui.clip_rect();
        let ys = &self.offsets;
        if let Some(i) = reveal.filter(|i| *i < items.len()) {
            ui.scroll_to_rect(
                Rect::from_min_size(
                    pos2(ui.cursor().left(), top + ys[i] + 2.),
                    vec2(width, ys[i + 1] - ys[i] - 4.),
                ),
                None,
            );
        }
        // Keep a spare row at either edge for drag targets and rounding.
        let start = ys
            .partition_point(|y| top + y < clip.top())
            .saturating_sub(2);
        let end = (ys.partition_point(|y| top + y < clip.bottom()) + 1).min(items.len());
        ui.add_space(ys[start]);
        (start..end, ys[items.len()] - ys[end])
    }
}

// Offscreen rows need no Markdown parsing, image decoding or task lookup.
fn height(item: &Entry, width: f32, dense: bool) -> f32 {
    if dense {
        return 68.;
    }
    if item.files.iter().any(|f| is_image(&f.name)) {
        return 124.;
    }
    let body = item.preview_body().trim();
    if item.snippet_title.is_empty()
        && !body.contains('\n')
        && body.chars().nth(((width - 90.) / 9.) as usize).is_none()
    {
        78.
    } else {
        109.
    }
}

pub(super) fn row(
    ui: &mut Ui,
    app: &mut App,
    index: usize,
    state: RowState,
) -> (Response, Response, Option<Response>, Option<Task>) {
    let item = &app.rows[index];
    let width = ui.available_width();
    let (_, rect) = ui.allocate_space(vec2(width, height(item, width, state.dense)));
    let card = rect.shrink2(vec2(10., 2.));
    let star_area = Rect::from_center_size(card.right_top() + vec2(-25., 23.), Vec2::splat(28.));
    let row = ui
        .interact(card, Id::new(("open", item.id)), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::PointingHand);
    let star = ui
        .interact(
            star_area,
            Id::new(("star", item.id)),
            if item.trashed_at.is_some() {
                Sense::hover()
            } else {
                Sense::click_and_drag()
            },
        )
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if item.trashed_at.is_some() {
            "Восстановите запись, чтобы изменить её"
        } else if item.starred {
            "Убрать из важных"
        } else {
            "Отметить важной"
        });
    if !ui.is_rect_visible(rect) {
        return (row, star, None, None);
    }
    let colors = palette(ui.ctx());
    let p = ui.painter();
    let star_hot = star.hovered() || star.has_focus() || star.is_pointer_button_down_on();
    let hovered = row.hovered() || row.has_focus() || star_hot;
    let selected = state.checked.unwrap_or(state.current);
    let left = card.left() + if state.checked.is_some() { 42. } else { 16. };
    let right = card.right() - 16.;
    let hover = hover_amount(ui, row.id, hovered);
    if selected || hover > 0. {
        let fill = if selected {
            mix(colors.selected, colors.ink, (5. * hover).round() as u32)
        } else {
            colors.hover.gamma_multiply(hover)
        };
        p.rect_filled(card, 10, fill);
        if selected && state.checked.is_none() {
            let strip =
                Rect::from_min_size(card.min + vec2(0., 13.), vec2(3.5, card.height() - 26.));
            p.rect_filled(strip, 2, colors.accent);
        }
    } else if state.divider {
        p.hline(
            left..=right,
            rect.bottom() - 0.5,
            Stroke::new(1_f32, colors.line),
        );
    }

    let check = state.checked.map(|checked| {
        checkmark(
            ui,
            Rect::from_center_size(card.left_top() + vec2(21., 23.), Vec2::splat(28.)),
            Id::new(("check-note", item.id)),
            checked,
            false,
            if checked {
                "Снять отметку"
            } else {
                "Выбрать запись"
            },
        )
    });
    if state.dragging {
        p.rect_stroke(
            card,
            8,
            Stroke::new(1.5_f32, colors.accent),
            StrokeKind::Inside,
        );
    }

    let photo = item.files.iter().find(|f| is_image(&f.name));
    let mut text_area = Rect::from_min_max(
        pos2(left, rect.top() + 13.),
        pos2(right, rect.bottom() - 34.),
    );
    if let Some(file) = photo {
        let side = if state.dense || text_area.width() < 210. {
            42.
        } else {
            66.
        };
        let target = Rect::from_min_size(pos2(right - side, rect.top() + 17.), Vec2::splat(side));
        picture(
            ui,
            target,
            app.thumbnails.texture(ui.ctx(), &file.path),
            colors,
        );
        text_area.max.x = target.left() - 12.;
    }
    // Hidden entries are absent from the reminder index. Keep their task
    // appearance but never offer completion there.
    let archived;
    let task = if app.filter.hidden()
        && item.syntax.is_none()
        && task_tags::primary(item.preview_body(), &item.tags)
    {
        archived = task_tags::parse(item.id, item.preview_body(), item.manual_tags());
        archived.first()
    } else {
        app.primary_task(item)
    };
    let mut title_area = Rect::from_min_size(text_area.min, vec2(text_area.width(), 24.));
    if photo.is_none() {
        title_area.max.x -= 24.;
    }
    if item.pinned {
        controls::glyph(
            p,
            title_area.left_center() + vec2(7., 0.),
            icon::PUSH_PIN,
            15.,
            colors.accent,
        );
        title_area.min.x += 21.;
    }
    let mut toggle = None;
    if let Some(task) = task {
        let center = title_area.left_center() + vec2(7.5, 0.);
        if task_status(
            ui,
            task,
            center,
            colors,
            !app.filter.hidden() && state.checked.is_none(),
        ) {
            toggle = Some(task.clone());
        }
        title_area.min.x += 22.;
    } else if let Some(syntax) = &item.syntax {
        tag_icons::language(ui.ctx(), syntax, 16.).paint(
            ui,
            title_area.left_center() + vec2(7.5, 0.),
            16.,
            colors.muted,
        );
        title_area.min.x += 22.;
    }
    if app.articles.contains(&item.id) {
        controls::glyph(
            p,
            title_area.left_center() + vec2(7.5, 0.),
            icon::GLOBE,
            16.,
            colors.muted,
        );
        title_area.min.x += 22.;
    }
    summary(p, item, task, title_area, text_area, colors);
    let y = rect.bottom()
        - if rect.height() < 100. {
            20.
        } else if photo.is_some() {
            24.
        } else {
            28.
        };
    let right = if state.dense {
        text_area.right()
    } else {
        right
    };
    metadata(
        app,
        p,
        Rect::from_center_size(pos2((left + right) / 2., y), vec2(right - left, 20.)),
        item,
        task,
        colors,
    );
    if item.trashed_at.is_none() && (item.starred || hover > 0.) {
        if photo.is_some() {
            p.rect_filled(star_area.shrink(2.), 7, colors.panel.gamma_multiply(0.92));
        }
        if star_hot {
            let strength = if star.is_pointer_button_down_on() {
                36
            } else {
                21
            };
            p.rect_filled(star_area, 8, mix(colors.panel, colors.gold, strength));
        }
        controls::glyph(
            p,
            star_area.center(),
            if item.starred { "★" } else { icon::STAR },
            15.,
            if item.starred || star_hot {
                colors.gold
            } else {
                colors.muted.gamma_multiply(hover)
            },
        );
    }
    (row, star, check, toggle)
}

// Crop only the card preview. The viewer and the source file keep their aspect ratio.
fn picture(ui: &Ui, rect: Rect, texture: Option<TextureHandle>, c: Palette) {
    let Some(texture) = texture else {
        thumbnail(ui, rect, None, c);
        return;
    };
    let size = texture.size_vec2();
    let uv_size = Vec2::splat(size.min_elem()) / size;
    Image::new(&texture)
        .uv(Rect::from_center_size(pos2(0.5, 0.5), uv_size))
        .corner_radius(8)
        .paint_at(ui, rect);
}

fn task_status(ui: &Ui, task: &Task, center: Pos2, c: Palette, enabled: bool) -> bool {
    let mut color = if task.done || task.priority >= 4 {
        c.muted
    } else {
        tasks::priority_color(task.priority, &c)
    };
    let mut clicked = false;
    if enabled {
        let hit = ui.interact(
            Rect::from_center_size(center, Vec2::splat(26.)),
            Id::new(("list-task", task.entry_id)),
            Sense::click(),
        );
        hit.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::Checkbox,
                ui.is_enabled(),
                task.done,
                &task.title,
            )
        });
        if hit.hovered() || hit.has_focus() {
            color = c.accent;
            ui.painter().circle_filled(center, 11., c.tint);
        }
        let hint = if task.done {
            "Вернуть в работу"
        } else if task.repeat.is_some() {
            "Выполнить и перенести на следующую дату"
        } else {
            "Выполнить"
        };
        clicked = hit
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint)
            .clicked();
    }
    if task.done {
        ui.painter().circle_filled(center, 7., color);
        controls::glyph(ui.painter(), center, icon::CHECK, 11., c.panel);
    } else {
        ui.painter()
            .circle_stroke(center, 6.6, Stroke::new(1.45_f32, color));
    }
    clicked
}

fn summary(p: &Painter, item: &Entry, task: Option<&Task>, heading: Rect, area: Rect, c: Palette) {
    let (mut title, mut preview) = markdown::cached_summary(p.ctx(), item);
    let font = bold_font(if area.width() < 190. { 15. } else { 17. });
    let code = item.syntax.is_some();
    if let Some(task) = task {
        title = task.title.chars().take(128).collect();
    } else if code {
        preview = item
            .preview_body()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .nth(usize::from(item.snippet_title.trim().is_empty()))
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect();
    }
    if title.is_empty() {
        title = item
            .files
            .first()
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "Запись".to_owned());
    } else if !code && task.is_none() && preview.is_empty() && area.height() > 40. {
        let wrapped = p.layout(title.clone(), font.clone(), c.ink, heading.width().max(1.));
        if wrapped.rows.len() > 1 {
            title = wrapped.rows[0].text();
            preview = wrapped.rows[1..].iter().map(|row| row.text()).collect();
        }
    }
    let done = task.is_some_and(|t| t.done);
    let ink = if done { c.muted } else { c.ink };
    line(p, heading, &title, font.clone(), ink);
    if done {
        let width = p
            .layout_no_wrap(title, font, ink)
            .size()
            .x
            .min(heading.width());
        p.hline(
            heading.left()..=heading.left() + width,
            heading.center().y,
            Stroke::new(1_f32, ink),
        );
    }
    if preview.is_empty() || area.height() < 40. {
        return;
    }
    let font = if code {
        FontId::monospace(14.)
    } else {
        FontId::proportional(15.)
    };
    let color = mix(c.muted, c.ink, 22);
    let mut job = text::LayoutJob::simple(preview, font, color, area.width().max(1.));
    job.wrap.max_rows = if !code && area.height() > 70. { 2 } else { 1 };
    job.sections[0].format.line_height = Some(21.);
    p.galley(area.min + vec2(0., 28.), p.layout_job(job), color);
}

fn metadata(app: &App, p: &Painter, area: Rect, item: &Entry, task: Option<&Task>, c: Palette) {
    let today = Local::now().date_naive();
    let mut color = c.muted;
    let mut label = if let Some(task) = task {
        let due = tasks::visible_due(task, today);
        if !task.done && due.is_some_and(|d| d <= today) {
            color = c.accent;
        }
        let mut when = task_date::label(due, today);
        if let Some(time) = task.time {
            when.push_str(&format!(", {}", time.format("%H:%M")));
        }
        when
    } else {
        short_date(item.created_at, today)
    };
    let font = FontId::proportional(if area.width() < 205. { 12. } else { 13.5 });
    let mut area = area;
    let mark = |area: &mut Rect, name: &str, ink| {
        if area.width() >= 16. {
            controls::glyph(p, area.left_center() + vec2(7., 0.), name, 14., ink);
        }
        area.min.x += 18.;
    };
    if task.is_some() {
        mark(&mut area, icon::CALENDAR_BLANK, color);
    }
    let date = p.layout_no_wrap(std::mem::take(&mut label), font.clone(), color);
    if date.size().x > area.width() {
        if area.width() > 0. {
            line(p, area, date.text(), font, color);
        }
        return;
    }
    let top = label_top(p, area.center().y, font.clone());
    let x = area.left();
    area.min.x += date.size().x + 8.;
    p.galley(pos2(x, top), date, color);
    if task.is_some_and(|t| t.repeat.is_some()) {
        mark(&mut area, icon::REPEAT, color);
    }
    area.min.x += 4.;
    use crate::store::links::Target;
    let task_count = app
        .links
        .outgoing(Target::Note(item.id))
        .iter()
        .filter(|link| matches!(link.target, Target::Task(..)))
        .count();
    if task_count > 0 && area.width() > 38. {
        mark(&mut area, icon::CHECK_CIRCLE, c.muted);
        let count = p.text(
            area.left_top() + vec2(0., top - area.top()),
            Align2::LEFT_TOP,
            task_count,
            font.clone(),
            c.muted,
        );
        area.min.x = count.right() + 10.;
    }
    if !item.files.is_empty() && (item.files.len() > 1 || !is_image(&item.files[0].name)) {
        mark(&mut area, icon::PAPERCLIP, c.muted);
        label.push_str(&format!("{}   ", item.files.len()));
    }
    if area.width() <= 0. {
        return;
    }
    let syntax = item.tags.iter().rfind(|tag| snippets::is_snippet(tag));
    let others = item
        .tags
        .iter()
        .filter(|t| Some(*t) != syntax && !task_tags::builtin(t));
    if let Some(code) = &item.syntax {
        label.push_str(&format!("{}   ", syntax_label(code)));
    }
    if app.articles.contains(&item.id) {
        label.push_str("Статья   ");
    }
    for tag in others.take(5) {
        label.push_str(&format!("#{tag}   "));
    }
    if !label.is_empty() {
        line(p, area, label.trim_end(), font, c.muted);
    }
}
