//! All action buttons share the same rest, hover, focus and press treatment.
use super::*;
use theme::mix;

pub(super) fn hover_amount(ui: &Ui, id: Id, hot: bool) -> f32 {
    ui.ctx().animate_bool_with_time(id.with("hover"), hot, 0.10)
}

// Phosphor sits on a different baseline from the selected interface font.
// Center standalone marks by their ink, maintaining a full-sized hit target.
pub(super) fn glyph(p: &Painter, center: Pos2, mark: &str, size: f32, color: Color32) {
    let galley = p.layout_no_wrap(mark.to_owned(), FontId::proportional(size), color);
    if galley.mesh_bounds.is_positive() {
        p.galley(
            center - galley.mesh_bounds.center().to_vec2(),
            galley,
            color,
        );
    }
}

// Use one baseline per font and size so digits, Cyrillic, and Latin labels
// stay aligned even when the current string has descenders or punctuation.
pub(super) fn label_top(p: &Painter, center_y: f32, font: FontId) -> f32 {
    let caps = p.layout_no_wrap("H".to_owned(), font, Color32::WHITE);
    center_y - caps.mesh_bounds.center().y
}

fn icon_button(ui: &mut Ui, glyph: &str, hint: &str, ink: Color32, side: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
    if ui.is_rect_visible(rect) {
        let c = palette(ui.ctx());
        let accent = if glyph == icon::TRASH {
            c.red
        } else if ink == c.muted {
            c.accent
        } else {
            ink
        };
        let pressed = response.is_pointer_button_down_on();
        let hot = response.hovered() || response.has_focus() || pressed;
        let p = ui.painter();
        let hover = hover_amount(ui, response.id, hot);
        if ui.is_enabled() && (pressed || hover > 0.) {
            let fill = if pressed {
                mix(c.panel, accent, 31)
            } else {
                mix(c.panel, accent, 16).gamma_multiply(hover)
            };
            p.rect_filled(rect, (side * 0.30) as u8, fill);
        }
        self::glyph(
            p,
            rect.center(),
            glyph,
            if side > 24. { 20. } else { 15. },
            if hot { accent } else { ink },
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
}

pub(super) fn tool(ui: &mut Ui, glyph: &str, hint: &str, color: Color32) -> Response {
    icon_button(ui, glyph, hint, color, 32.)
}

pub(super) fn small_tool(ui: &mut Ui, glyph: &str, hint: &str, color: Color32) -> Response {
    icon_button(ui, glyph, hint, color, 22.)
}

pub(super) fn star(ui: &mut Ui, on: bool) -> Response {
    let c = palette(ui.ctx());
    if on {
        tool(ui, "★", "Убрать из важных", c.gold)
    } else {
        tool(ui, icon::STAR, "Отметить важной", c.muted)
    }
}

enum Kind {
    Standard,
    Primary,
    Destructive,
    Compact,
    CompactDanger,
    Key,
    Chip,
    Tab(bool),
}

fn action(ui: &mut Ui, label: String, kind: Kind) -> Response {
    action_enabled(ui, label, kind, true)
}

pub(super) fn compact_action(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    action_enabled(ui, label.to_owned(), Kind::Compact, enabled)
}

fn action_enabled(ui: &mut Ui, label: String, kind: Kind, enabled: bool) -> Response {
    let c = palette(ui.ctx());
    let filled = matches!(kind, Kind::Primary | Kind::Destructive);
    let (rest, ink, height) = match kind {
        Kind::Primary => (c.fill, c.on_fill, 35.),
        Kind::Destructive => (c.red, c.on_fill, 34.),
        Kind::Standard => (c.pale, c.ink, 34.),
        Kind::Compact => (Color32::TRANSPARENT, c.ink, 26.),
        Kind::CompactDanger => (c.tint, c.red, 26.),
        Kind::Key => (c.list, c.muted, 24.),
        Kind::Chip => (c.tint, c.accent, 25.),
        Kind::Tab(true) => (c.selected, c.accent, 32.),
        Kind::Tab(false) => (Color32::TRANSPARENT, c.muted, 32.),
    };
    let (hover, pressed) = if filled {
        let edge = if c.dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        (mix(rest, edge, 14), mix(rest, edge, 25))
    } else if matches!(kind, Kind::Standard | Kind::Compact) {
        (mix(c.panel, c.ink, 14), mix(c.panel, c.ink, 22))
    } else {
        let base = if rest == Color32::TRANSPARENT {
            c.panel
        } else {
            rest
        };
        let accent = if matches!(kind, Kind::CompactDanger) {
            c.red
        } else {
            c.accent
        };
        (mix(base, accent, 15), mix(base, accent, 25))
    };
    let font = if matches!(kind, Kind::Key) {
        FontId::proportional(12.5)
    } else if height < 30. {
        FontId::proportional(13.5)
    } else if filled {
        bold_font(14.)
    } else {
        FontId::proportional(14.5)
    };
    // A scoped button gets a child Ui and cannot ask the parent to wrap
    // after its label has been measured. Move the entire control first.
    if ui.layout().main_wrap() && ui.layout().is_horizontal() {
        let width = ui
            .painter()
            .layout_no_wrap(label.clone(), font.clone(), ink)
            .size()
            .x
            + if height < 30. { 18. } else { 26. };
        let room = ui.available_size_before_wrap().x;
        if room < width && room + 1. < ui.max_rect().width() {
            ui.end_row();
        }
    }
    // Keep egui's button semantics, including disabled and keyboard states.
    // Setting a fixed Button::fill would override all three widget visuals.
    ui.scope(|ui| {
        if !enabled {
            ui.disable();
        }
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.weak_bg_fill = rest;
        widgets.hovered.weak_bg_fill = hover;
        widgets.active.weak_bg_fill = pressed;
        ui.spacing_mut().button_padding = if height < 30. {
            vec2(8., 3.)
        } else {
            vec2(12., 6.)
        };
        let stroke = if matches!(kind, Kind::Key) {
            Stroke::new(1_f32, c.line)
        } else {
            Stroke::NONE
        };
        let radius = match kind {
            Kind::Chip => 12,
            Kind::Key | Kind::Compact | Kind::CompactDanger => 6,
            _ => 9,
        };
        let mark = if matches!(kind, Kind::Chip) {
            tag_icons::get(ui.ctx(), &label)
        } else {
            None
        };
        let title = |s| RichText::new(s).font(font).color(ink);
        let button = match mark {
            Some(tag_icons::Mark::Glyph(glyph)) => Button::new(title(format!("{glyph}  {label}"))),
            Some(tag_icons::Mark::Texture(texture)) => Button::image_and_text(
                Image::new((texture.id(), Vec2::splat(14.))).tint(ink),
                title(label),
            ),
            None => Button::new(title(label)),
        };
        ui.add(
            button
                .min_size(vec2(0., height))
                .corner_radius(radius)
                .stroke(stroke),
        )
    })
    .inner
    .on_hover_cursor(CursorIcon::PointingHand)
}

pub(super) fn button(ui: &mut Ui, text: impl Into<String>) -> Response {
    action(ui, text.into(), Kind::Standard)
}

pub(super) fn compact_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    action(ui, text.into(), Kind::Compact)
}

pub(super) fn compact_danger(ui: &mut Ui, text: &str) -> Response {
    action(ui, text.to_owned(), Kind::CompactDanger)
}

pub(super) fn popup_action(
    ui: &mut Ui,
    action: &str,
    shortcut: &str,
    width: f32,
    c: Palette,
) -> Response {
    let (rect, button) = ui.allocate_exact_size(vec2(width, 38.), Sense::click());
    let fill = if button.hovered() || button.has_focus() {
        theme::mix(c.fill, c.ink, 12)
    } else {
        c.fill
    };
    ui.painter().rect_filled(rect, 9, fill);
    ui.painter().text(
        rect.left_center() + vec2(13., 0.),
        Align2::LEFT_CENTER,
        action,
        bold_font(14.),
        c.on_fill,
    );
    ui.painter().text(
        rect.right_center() - vec2(13., 0.),
        Align2::RIGHT_CENTER,
        shortcut,
        FontId::proportional(12.),
        theme::mix(c.on_fill, fill, 10),
    );
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), action));
    button.on_hover_cursor(CursorIcon::PointingHand)
}

pub(super) fn primary(ui: &mut Ui, text: impl Into<String>) -> Response {
    action(ui, text.into(), Kind::Primary)
}

pub(super) fn destructive(ui: &mut Ui, text: &str) -> Response {
    action(ui, text.to_owned(), Kind::Destructive)
}

pub(super) fn keycap(ui: &mut Ui, label: &str) -> Response {
    action(ui, label.to_owned(), Kind::Key)
}

pub(super) fn tag_chip(ui: &mut Ui, label: &str) -> Response {
    action(ui, label.to_owned(), Kind::Chip)
}

pub(super) fn tab_button(ui: &mut Ui, label: &str, active: bool) -> Response {
    action(ui, label.to_owned(), Kind::Tab(active))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_and_labels_share_the_same_optical_center() {
        for (family, size, scale) in [
            ("Inter", 15, 1.),
            ("Ubuntu Light", 17, 1.25),
            ("Hack", 13, 1.5),
        ] {
            let ctx = Context::default();
            let mut prefs = stash::typography::Fonts::default();
            prefs.interface.family = family.to_owned();
            prefs.interface.size = size;
            setup_with_fonts(&ctx, &prefs);
            ctx.set_pixels_per_point(scale);
            let center = pos2(28., 55.);
            let out = ctx.run(Default::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    glyph(ui.painter(), center, icon::HASH, 18., Color32::WHITE);
                    glyph(
                        ui.painter(),
                        center + vec2(40., 0.),
                        icon::CODE,
                        16.,
                        Color32::WHITE,
                    );
                    let rect = Rect::from_center_size(center + vec2(130., 0.), vec2(100., 24.));
                    list::line(
                        ui.painter(),
                        rect,
                        "ТЕГИ",
                        FontId::proportional(16.),
                        Color32::WHITE,
                    );
                });
            });
            let mut count = 0;
            for shape in out.shapes {
                if let Shape::Text(label) = shape.shape {
                    let ink = label.visual_bounding_rect().center();
                    assert!(
                        (ink.y - center.y).abs() <= 1.,
                        "{family} {} at {ink:?}",
                        label.galley.text()
                    );
                    count += 1;
                }
            }
            assert_eq!(count, 3);
        }
    }

    // Inspect what egui actually paints. A fixed fill or a disabled frame can
    // suppress hover feedback even if all theme colors are correct.
    fn frame(ctx: &Context, events: Vec<Event>) -> (FullOutput, Vec<Response>) {
        let mut responses = Vec::new();
        let output = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        responses = vec![
                            tool(ui, icon::PENCIL, "Править", palette(ctx).muted),
                            small_tool(ui, icon::X, "Закрыть", palette(ctx).muted),
                            star(ui, true),
                            button(ui, "Отмена"),
                            primary(ui, "Готово"),
                            destructive(ui, "Удалить"),
                            compact_button(ui, "Ещё"),
                            compact_danger(ui, "Сброс"),
                            keycap(ui, "Esc"),
                            tag_chip(ui, "#тег"),
                            tab_button(ui, "Тема", true),
                            tab_button(ui, "Папка", false),
                        ];
                    });
                });
            },
        );
        (output, responses)
    }

    fn fill(output: &FullOutput, rect: Rect) -> Color32 {
        output
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.rect.contains(rect.center()) && r.rect.width() <= rect.width() + 1. =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .unwrap_or(Color32::TRANSPARENT)
    }

    #[test]
    fn keyboard_focus_highlights_icons_and_disabled_buttons_stay_inactive() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        theme::STASH.apply(&ctx);
        let (rest, buttons) = frame(&ctx, vec![]);
        let icon = &buttons[0];
        icon.request_focus();
        let (focused, buttons) = frame(&ctx, vec![]);
        assert!(buttons[0].has_focus());
        assert_ne!(fill(&rest, icon.rect), fill(&focused, icon.rect));
        buttons[0].surrender_focus();

        let disabled = |events| {
            let mut rect = Rect::NOTHING;
            let output = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        ui.disable();
                        let response = primary(ui, "Сохранить");
                        assert!(!response.hovered());
                        rect = response.rect;
                    });
                },
            );
            (rect, fill(&output, rect))
        };
        let (rect, rest) = disabled(vec![]);
        assert_eq!(disabled(vec![Event::PointerMoved(rect.center())]).1, rest);
    }

    #[test]
    fn buttons_highlight_then_return_to_rest_in_every_theme() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        for preset in theme::THEMES.iter().chain(theme::COLLECTION) {
            preset.apply(&ctx);
            let (rest, buttons) = frame(&ctx, vec![Event::PointerGone]);
            for (i, button) in buttons.iter().enumerate() {
                let rect = button.rect;
                let pos = rect.center();
                let (hover, hot) = frame(&ctx, vec![Event::PointerMoved(pos)]);
                assert_eq!(hot[i].rect, rect);
                assert_eq!(hover.platform_output.cursor_icon, CursorIcon::PointingHand);
                assert_ne!(
                    fill(&rest, rect),
                    fill(&hover, rect),
                    "{} button {i}",
                    preset.id
                );
                let click = |pressed| Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                };
                let (down, _) = frame(&ctx, vec![click(true)]);
                assert_ne!(
                    fill(&hover, rect),
                    fill(&down, rect),
                    "{} button {i}",
                    preset.id
                );
                let (_, up) = frame(&ctx, vec![click(false)]);
                assert!(up[i].clicked());
                let (mut away, _) = frame(&ctx, vec![Event::PointerMoved(pos2(2., 2.))]);
                if i < 3 {
                    // Icon backgrounds fade out over 100 ms.
                    assert_ne!(fill(&away, rect), fill(&rest, rect));
                    for _ in 0..7 {
                        away = frame(&ctx, vec![]).0;
                    }
                }
                assert_eq!(fill(&away, rect), fill(&rest, rect));
            }
        }
    }
}
