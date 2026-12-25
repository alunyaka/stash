use super::*;
use crate::store::TagIcon;
use std::path::PathBuf;
use tag_icons::Mark;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct IconPicker {
    path: String,
    query: String,
    focus: bool,
    remove: Option<i64>,
    error: Option<String>,
}

impl IconPicker {
    pub(crate) fn cancel_delete(&mut self) -> bool {
        self.remove.take().is_some()
    }

    pub(super) fn new(path: String) -> Self {
        Self {
            path,
            query: String::new(),
            focus: true,
            remove: None,
            error: None,
        }
    }
}

const COLS: usize = 10;
const CELL: f32 = 42.;
const WIDTH: f32 = CELL * COLS as f32 + 4.;

fn tile(ui: &mut Ui, label: &str, mark: Mark, on: bool, c: Palette) -> Response {
    let (area, r) = ui.allocate_exact_size(Vec2::splat(CELL), Sense::click());
    let r = r.on_hover_cursor(CursorIcon::PointingHand);
    r.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, on, label));
    if ui.is_rect_visible(area) {
        let hot = r.hovered() || r.has_focus();
        let ink = if on {
            let fill = if hot {
                theme::mix(c.fill, c.ink, 16)
            } else {
                c.fill
            };
            ui.painter().circle_filled(area.center(), 18., fill);
            c.on_fill
        } else if hot {
            let weight = if r.is_pointer_button_down_on() {
                26
            } else {
                14
            };
            ui.painter()
                .circle_filled(area.center(), 18., theme::mix(c.panel, c.accent, weight));
            c.accent
        } else {
            theme::mix(c.ink, c.panel, 18)
        };
        mark.paint(ui, area.center(), 23., ink);
    }
    r
}

fn search(ui: &mut Ui, picker: &mut IconPicker, c: Palette) -> (bool, bool) {
    let id = Id::new("icon-query");
    let mut reset = picker.focus;
    if picker.focus {
        text_edit::TextEditState::default().store(ui.ctx(), id);
    }
    let response = Frame::new()
        .fill(c.pale)
        .corner_radius(10)
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_width(WIDTH - 20.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                ui.label(
                    RichText::new(icon::MAGNIFYING_GLASS)
                        .size(18.)
                        .color(c.muted),
                );
                let w = ui.available_width() - 28.;
                let input = ui.add(
                    TextEdit::singleline(&mut picker.query)
                        .id(id)
                        .frame(false)
                        .margin(Margin::ZERO)
                        .desired_width(w)
                        .min_size(vec2(w, 24.))
                        .vertical_align(Align::Center)
                        .hint_text(RichText::new("Поиск значков").color(c.muted)),
                );
                if !picker.query.is_empty()
                    && small_tool(ui, icon::X, "Очистить поиск", c.muted).clicked()
                {
                    picker.query.clear();
                    reset = true;
                    input.request_focus();
                }
                input
            })
            .inner
        })
        .inner;
    if std::mem::take(&mut picker.focus) {
        response.request_focus();
    }
    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    (enter, reset || response.changed())
}

fn choices(
    ui: &mut Ui,
    app: &App,
    picker: &mut IconPicker,
    enter: bool,
    reset: bool,
    c: Palette,
) -> Option<TagIcon> {
    let query = picker.query.trim().to_lowercase();
    let current = app.catalog.icons.get(&picker.path.to_lowercase());
    let mut picked = None;
    let mut first = None;
    let custom: Vec<_> = app
        .icons
        .custom
        .iter()
        .filter(|i| i.data.name.to_lowercase().contains(&query))
        .collect();
    let symbols: Vec<_> = icon_catalog::SYMBOLS
        .iter()
        .filter(|s| s.matches(&query))
        .collect();
    let reserve = if picker.error.is_some() { 289. } else { 248. };
    let height = (ui.ctx().screen_rect().height() - reserve).clamp(CELL * 2., CELL * 6.);
    // With exactly six complete rows, leave a thin hint that more are below.
    ui.spacing_mut().scroll.floating_width = 3.;
    ui.spacing_mut().scroll.dormant_handle_opacity = 0.24;
    let mut scroll = ScrollArea::vertical().id_salt("tag-icon-grid");
    if reset {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    scroll
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if symbols.is_empty() && custom.is_empty() {
                ui.add_space(height * 0.35);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(icon::MAGNIFYING_GLASS)
                            .size(24.)
                            .color(c.muted),
                    );
                    ui.label(small("Значков не найдено").color(c.muted));
                });
            }
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            if !custom.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(bold("Свои", 13.).color(c.muted));
                    ui.add_space(12.);
                    ui.label(small("Правый клик — удалить из набора").color(c.muted));
                });
                ui.add_space(4.);
                for row in custom.chunks(COLS) {
                    ui.horizontal(|ui| {
                        if !ui.is_rect_visible(Rect::from_min_size(
                            ui.cursor().min,
                            vec2(WIDTH, CELL),
                        )) && !(enter && first.is_none())
                        {
                            ui.allocate_space(vec2(CELL * row.len() as f32, CELL));
                            return;
                        }
                        for item in row {
                            let icon = TagIcon::Custom(item.data.id);
                            let mark = item.mark(ui.ctx());
                            let valid = mark.is_some();
                            let r = tile(
                                ui,
                                &item.data.name,
                                mark.unwrap_or(Mark::Glyph(icon::WARNING)),
                                current == Some(&icon),
                                c,
                            )
                            .on_hover_text(&item.data.name);
                            if r.secondary_clicked() {
                                picker.remove = Some(item.data.id);
                            }
                            if valid {
                                first.get_or_insert_with(|| icon.clone());
                                if r.clicked() {
                                    picked = Some(icon);
                                }
                            }
                        }
                    });
                }
                if !symbols.is_empty() {
                    ui.add_space(10.);
                    ui.label(bold("Встроенные", 13.).color(c.muted));
                    ui.add_space(4.);
                }
            }
            for row in symbols.chunks(COLS) {
                ui.horizontal(|ui| {
                    for s in row {
                        let on = matches!(current, Some(TagIcon::Builtin(key)) if key == s.id);
                        let r =
                            tile(ui, s.label, Mark::Glyph(s.glyph), on, c).on_hover_text(s.label);
                        first.get_or_insert_with(|| TagIcon::Builtin(s.id.to_owned()));
                        if r.clicked() {
                            picked = Some(TagIcon::Builtin(s.id.to_owned()));
                        }
                    }
                });
            }
        });
    if enter && !query.is_empty() {
        first
    } else {
        picked
    }
}

fn import(app: &mut App, path: &str, file: &std::path::Path) -> anyhow::Result<()> {
    let (name, svg) = tag_svg::read(file)?;
    tag_svg::mask(&svg)?;
    app.change_icon(path, IconChange::Import { name, svg })
}

fn delete(ui: &mut Ui, app: &App, picker: &mut IconPicker, id: i64, c: Palette) -> bool {
    let Some(item) = app.icons.custom.iter().find(|i| i.data.id == id) else {
        picker.remove = None;
        return false;
    };
    ui.label(bold("Удалить значок из набора?", 19.));
    ui.add(Label::new(RichText::new(&item.data.name).color(c.accent)).truncate());
    let count = app
        .catalog
        .icons
        .values()
        .filter(|i| **i == TagIcon::Custom(id))
        .count();
    if count > 0 {
        ui.label(format!(
            "Тегов с этим значком — {count}. У них появится стандартный значок."
        ));
    }
    ui.label(small("Теги, заметки и исходный SVG сохранятся.").color(c.muted));
    ui.add_space(6.);
    ui.allocate_ui_with_layout(
        vec2(WIDTH, 34.),
        Layout::right_to_left(Align::Center),
        |ui| {
            let remove = destructive(ui, "Удалить значок").clicked();
            if button(ui, "Отмена").clicked() {
                picker.remove = None;
            }
            remove
        },
    )
    .inner
}

fn header(ui: &mut Ui, app: &App, path: &str, c: Palette) -> bool {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(42.), Sense::hover());
        ui.painter().rect_filled(rect, 12, c.tint);
        let default = if app.catalog.is_parent(path) {
            icon::FOLDER_SIMPLE
        } else {
            icon::TAG_SIMPLE
        };
        tag_icons::get(ui.ctx(), path)
            .unwrap_or(Mark::Glyph(default))
            .paint(ui, rect.center(), 24., c.accent);
        ui.add_space(2.);
        ui.allocate_ui_with_layout(
            vec2(WIDTH - 104., 42.),
            Layout::top_down(Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.y = 1.;
                ui.label(bold("Значок тега", 19.));
                let name = format!("#{path}");
                ui.add(Label::new(small(&name).color(c.muted)).truncate())
                    .on_hover_text(name);
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            tool(ui, icon::X, "Закрыть", c.muted).clicked()
        })
        .inner
    })
    .inner
}

fn actions(ui: &mut Ui, picker: &mut IconPicker, assigned: bool) -> (Option<PathBuf>, bool) {
    let mut file = None;
    ui.separator();
    let reset = ui
        .horizontal(|ui| {
            let add = button(ui, format!("{}  Добавить SVG", icon::PLUS)).on_hover_text(
                "Выберите или перетащите один файл SVG до 64 КиБ. Цвет значка зависит от темы.",
            );
            if add.clicked() {
                #[cfg(windows)]
                {
                    file = rfd::FileDialog::new()
                        .add_filter("Значок SVG", &["svg"])
                        .pick_file();
                }
                #[cfg(not(windows))]
                {
                    picker.error = Some("Перетащите файл SVG в это окно.".into());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = format!("{}  Сбросить", icon::ARROW_COUNTER_CLOCKWISE);
                ui.add_enabled_ui(assigned, |ui| compact_button(ui, text))
                    .inner
                    .on_hover_text("Вернуть стандартный значок этого тега")
                    .clicked()
            })
            .inner
        })
        .inner;
    ui.input(|i| match i.raw.dropped_files.as_slice() {
        [] => {}
        [dropped] if dropped.path.is_some() => file = dropped.path.clone(),
        _ => picker.error = Some("Перетащите один файл SVG.".into()),
    });
    (file, reset)
}

pub(super) fn show(app: &mut App, ctx: &Context, mut picker: IconPicker) {
    let c = palette(ctx);
    let mut cancel = false;
    let mut change = None;
    let mut file = None;
    let deleting = picker.remove.is_some();
    let response = Modal::new(Id::new(("tag-icon-picker", deleting)))
        .frame(border(c).corner_radius(16).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(WIDTH);
            if let Some(id) = picker.remove {
                if delete(ui, app, &mut picker, id, c) {
                    change = Some(IconChange::Remove(id));
                }
                return;
            }
            cancel = header(ui, app, &picker.path, c);
            ui.add_space(3.);
            let (enter, reset_scroll) = search(ui, &mut picker, c);
            if let Some(key) = choices(ui, app, &mut picker, enter, reset_scroll, c) {
                change = Some(IconChange::Assign(Some(key)));
            }
            if let Some(error) = &picker.error {
                ui.colored_label(c.red, error);
            }
            let assigned = app.catalog.icons.contains_key(&picker.path.to_lowercase());
            let (selected, reset) = actions(ui, &mut picker, assigned);
            file = selected;
            if reset {
                change = Some(IconChange::Assign(None));
            }
        });
    if cancel || response.should_close() {
        if deleting {
            picker.remove = None;
            app.confirm = Some(Confirm::Icon(picker));
        } else {
            app.confirm = None;
        }
        return;
    }
    let result = if let Some(file) = file {
        import(app, &picker.path, &file)
    } else if let Some(op) = change {
        app.change_icon(&picker.path, op)
    } else {
        app.confirm = Some(Confirm::Icon(picker));
        return;
    };
    match result {
        Ok(()) if !deleting => app.confirm = None,
        result => {
            picker.error = result.err().map(|e| e.to_string());
            picker.remove = None;
            app.confirm = Some(Confirm::Icon(picker));
        }
    }
    ctx.request_repaint();
}
