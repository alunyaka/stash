//! Preview a short note with each palette's actual text, accent and tag colours.
use super::*;
use stash::location::{SidebarCounters, TaskCounter};

#[derive(Default)]
pub struct Browser {
    pub query: String,
    tone: Option<bool>,
}

fn key(name: &str) -> String {
    name.trim()
        .to_lowercase()
        .replace('é', "e")
        .replace("tokyo", "tokio")
}

pub(super) fn show(ui: &mut Ui, app: &mut App, c: Palette) {
    ui.horizontal_wrapped(|ui| {
        for (show_counts, label) in [(false, "Палитры"), (true, "Счётчики")] {
            if tab_button(ui, label, app.settings.show_counters == show_counts).clicked() {
                app.settings.show_counters = show_counts;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.checkbox(&mut app.settings.compact_list, "Компактный список записей");
        });
    });
    let reserved = if app.settings.error.is_some() {
        328.
    } else {
        278.
    };
    let height = (ui.ctx().screen_rect().height() - reserved).clamp(108., 512.);
    if app.settings.show_counters {
        ScrollArea::vertical()
            .id_salt("sidebar-counters")
            .max_height(height + 38.)
            .show(ui, |ui| counters(ui, &mut app.settings.counters, c));
        return;
    }
    let selected = app.settings.preview.unwrap_or(app.theme);
    let browser = &mut app.settings.themes;
    let mut reset = false;
    ui.horizontal(|ui| {
        for (label, tone) in [
            ("Все", None),
            ("Светлые", Some(false)),
            ("Тёмные", Some(true)),
        ] {
            if tab_button(ui, label, browser.tone == tone).clicked() {
                browser.tone = tone;
                reset = true;
            }
        }
        ui.add_space(4.);
        Frame::new()
            .fill(c.pale)
            .corner_radius(9)
            .inner_margin(Margin::symmetric(9, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new(icon::MAGNIFYING_GLASS)
                            .size(17.)
                            .color(c.muted),
                    );
                    let width = ui.available_width() - 30.;
                    reset |= ui
                        .add(
                            TextEdit::singleline(&mut browser.query)
                                .id(Id::new("theme-search"))
                                .hint_text(RichText::new("Поиск тем").color(c.muted))
                                .frame(false)
                                .margin(Margin::ZERO)
                                .desired_width(width)
                                .min_size(vec2(width, 24.))
                                .vertical_align(Align::Center),
                        )
                        .changed();
                    if !browser.query.is_empty()
                        && small_tool(ui, icon::X, "Очистить поиск", c.muted).clicked()
                    {
                        browser.query.clear();
                        reset = true;
                    }
                });
            });
    });
    let query = key(&browser.query);
    let system = ui.ctx().system_theme();
    let mut scroll = ScrollArea::vertical()
        .id_salt("palettes")
        .min_scrolled_height(height)
        .max_height(height)
        .auto_shrink([false, false]);
    if reset {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    scroll.show(ui, |ui| {
        let columns = if ui.available_width() >= 736. { 4 } else { 3 };
        let width = (ui.available_width() - 12. - 10. * (columns - 1) as f32) / columns as f32;
        let mut found = false;
        for (title, presets) in [
            ("Коллекция", theme::COLLECTION),
            ("Stash и PES Notes", theme::THEMES),
        ] {
            let choices: Vec<_> = presets
                .iter()
                .copied()
                .filter(|item| {
                    browser
                        .tone
                        .is_none_or(|dark| item.colors(system).dark == dark)
                        && (query.is_empty() || key(item.name).contains(&query))
                })
                .collect();
            if choices.is_empty() {
                continue;
            }
            if found {
                ui.add_space(6.);
            }
            found = true;
            ui.horizontal(|ui| {
                ui.label(bold(title, 14.));
                ui.label(small(choices.len().to_string()).color(c.muted));
            });
            for row in choices.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.;
                    for &item in row {
                        if swatch(ui, item, selected.id == item.id, width, c).clicked() {
                            app.settings.preview = Some(item);
                            app.settings.error = None;
                            ui.ctx().request_repaint();
                        }
                    }
                });
            }
        }
        if !found {
            ui.add_space(height * 0.28);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Темы не найдены").color(c.muted));
                if compact_button(ui, "Сбросить фильтры").clicked() {
                    *browser = Browser::default();
                }
            });
        }
    });
}

fn counters(ui: &mut Ui, prefs: &mut SidebarCounters, c: Palette) {
    ui.add_space(12.);
    ui.label(bold("Счётчики в боковой панели", 17.));
    ui.add_space(6.);
    Frame::new()
        .fill(c.pale)
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold("Задачи", 15.));
            ui.horizontal_wrapped(|ui| {
                for (mode, label) in [
                    (TaskCounter::Hidden, "Скрыть"),
                    (TaskCounter::Overdue, "Только просроченные"),
                    (TaskCounter::BySection, "По разделам"),
                ] {
                    if tab_button(ui, label, prefs.tasks == mode).clicked() {
                        prefs.tasks = mode;
                    }
                }
            });
            let hint = match prefs.tasks {
                TaskCounter::Hidden => "Числа рядом с задачами и их разделами скрыты.",
                TaskCounter::Overdue => {
                    "Число просроченных задач у #tasks. Срок без времени истекает в конце дня."
                }
                TaskCounter::BySection => {
                    "У #tasks видно число активных задач, у каждого раздела — число задач в нём."
                }
            };
            ui.label(small(hint).color(c.muted));
        });
    ui.add_space(8.);
    ui.columns(2, |columns| {
        columns[0].checkbox(&mut prefs.entries, "Все записи и фильтры");
        columns[0].checkbox(&mut prefs.tags, "Теги");
        columns[0].checkbox(&mut prefs.snippets, "Сниппеты и языки");
        columns[1].checkbox(&mut prefs.files, "Файлы");
        columns[1].checkbox(&mut prefs.archive, "Архив");
        columns[1].checkbox(&mut prefs.trash, "Корзина");
    });
    ui.add_space(10.);
}

fn swatch(
    ui: &mut Ui,
    choice: &'static Preset,
    selected: bool,
    width: f32,
    c: Palette,
) -> Response {
    let (_, rect) = ui.allocate_space(vec2(width, 108.));
    let response = ui
        .interact(rect, Id::new(("theme", choice.id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, choice.name)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let sample = choice.colors(ui.ctx().system_theme());
    let p = ui.painter();
    let hot = response.hovered() || response.has_focus();
    let highlight = hover_amount(ui, response.id, hot);
    let card = rect.shrink(1.);
    p.rect_filled(card, 10, sample.panel);
    let edge = if selected || hot { c.accent } else { c.line };
    p.rect_stroke(
        card,
        10,
        Stroke::new(if selected { 2.5 } else { 1. + highlight }, edge),
        StrokeKind::Inside,
    );
    let inner = card.shrink(12.);
    let title = if width >= 184. { 14.5 } else { 13.5 };
    let start = inner.left_top();
    list::line(
        p,
        Rect::from_min_size(start, vec2(inner.width(), 18.)),
        choice.name,
        bold_font(title),
        sample.accent,
    );
    let text = |x, y, label: &str, color| {
        p.text(
            start + vec2(x, y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.5),
            color,
        );
    };
    text(0., 34., "План на неделю", sample.ink);
    text(0., 51., "Сегодня, 10:30", sample.muted);
    let tag = Rect::from_min_size(start + vec2(0., 63.), vec2(64., 20.));
    p.rect_filled(tag, 6, sample.tint);
    text(6., 73., "#работа", sample.accent);
    if selected {
        let center = inner.right_bottom() - vec2(9., 9.);
        p.circle_filled(center, 9., sample.fill);
        p.text(
            center,
            Align2::CENTER_CENTER,
            icon::CHECK,
            FontId::proportional(14.),
            sample.on_fill,
        );
    }
    response
}
