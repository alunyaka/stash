//! Local image viewer. Panning and zooming only affect this overlay.
use super::*;
use crate::store::{is_image, Entry, GalleryItem};
use std::sync::Arc;

pub(crate) struct Viewer {
    items: Arc<[GalleryItem]>,
    index: usize,
    gallery: bool,
    cache: Thumbnails,
    zoom: Option<f32>,
    pan: Vec2,
    rendered: Option<f32>,
    anchor: Vec2,
}

impl Viewer {
    pub(super) fn new(
        ctx: &Context,
        items: Arc<[GalleryItem]>,
        index: usize,
        gallery: bool,
    ) -> Self {
        Self {
            items,
            index,
            gallery,
            cache: Thumbnails::viewer(ctx),
            zoom: None,
            pan: Vec2::ZERO,
            rendered: None,
            anchor: Vec2::ZERO,
        }
    }

    pub(super) fn note(ctx: &Context, entry: &Entry, position: usize) -> Option<Self> {
        let items: Vec<_> = entry
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| is_image(&file.name))
            .map(|(position, file)| GalleryItem {
                entry_id: entry.id,
                position,
                file: file.clone(),
                created_at: entry.created_at,
                title: String::new(),
                tags: Vec::new(),
            })
            .collect();
        let index = items.iter().position(|i| i.position == position)?;
        Some(Self::new(ctx, items.into(), index, false))
    }

    fn step(&mut self, delta: isize) {
        let next = self
            .index
            .saturating_add_signed(delta)
            .min(self.items.len() - 1);
        if next != self.index {
            self.index = next;
            self.zoom = None;
            self.pan = Vec2::ZERO;
            self.rendered = None;
        }
    }

    fn canvas(&mut self, ui: &mut Ui, size: Vec2, image: &thumbnails::Loaded, c: Palette) {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter().rect_filled(rect, 10, c.pale);
        let original =
            vec2(image.pixels[0] as f32, image.pixels[1] as f32) / ui.ctx().pixels_per_point();
        let fit = (size.x / original.x).min(size.y / original.y).min(1.);
        let current = self.zoom.unwrap_or(fit);
        let mut zoom = current;
        let mut anchor = Vec2::ZERO;
        if response.hovered() {
            let scroll = ui.input(|i| i.raw_scroll_delta.y);
            if scroll != 0. {
                zoom *= (scroll * 0.004).clamp(-1., 1.).exp();
                if let Some(pos) = response.hover_pos() {
                    anchor = pos - rect.center();
                }
            }
        }
        if response.double_clicked() {
            if (current - 1.).abs() < 0.01 && fit < 1. || current > 1. {
                self.zoom = None;
                zoom = fit;
            } else {
                zoom = if fit == 1. { 2. } else { 1. };
                if let Some(pos) = response.interact_pointer_pos() {
                    anchor = pos - rect.center();
                }
            }
        }
        if response.dragged_by(PointerButton::Primary) {
            self.pan += response.drag_delta();
        }
        response.on_hover_cursor(if current > fit {
            CursorIcon::Grab
        } else {
            CursorIcon::ZoomIn
        });
        ui.add_space(2.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            ui.label(small(format!("{} × {}", image.pixels[0], image.pixels[1])).color(c.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tool(ui, icon::CORNERS_OUT, "Вписать в окно", c.muted).clicked() {
                    zoom = fit;
                    self.zoom = None;
                }
                if tool(ui, icon::PLUS, "Увеличить", c.muted).clicked() {
                    zoom *= 1.25;
                }
                if compact_button(ui, format!("{:.0} %", current * 100.))
                    .on_hover_text("Исходный размер · 100 %")
                    .clicked()
                {
                    zoom = 1.;
                }
                if tool(ui, icon::MINUS, "Уменьшить", c.muted).clicked() {
                    zoom /= 1.25;
                }
                if ui.available_width() > 260. {
                    ui.label(small("Колесо — масштаб  ·  ЛКМ — перемещение").color(c.muted));
                }
            });
        });
        zoom = zoom.clamp(fit.min(0.05), 16.);
        if zoom != current {
            ui.ctx().request_repaint();
            self.zoom = (zoom != fit).then_some(zoom);
            self.anchor = anchor;
        }
        // Ease towards the requested zoom, keeping the pixel under the cursor fixed.
        let previous = self.rendered.unwrap_or(current);
        let dt = ui.input(|i| i.stable_dt);
        let scale = if (zoom - previous).abs() > zoom * 0.001 {
            ui.ctx().request_repaint();
            zoom + (previous - zoom) * (-45. * dt).exp()
        } else {
            zoom
        };
        self.rendered = Some(scale);
        self.pan = self.anchor + (self.pan - self.anchor) * (scale / previous);
        self.pan = clamp_pan(self.pan, original * scale, size);
        let full = Rect::from_center_size(rect.center() + self.pan, original * scale);
        let painter = ui.painter().with_clip_rect(rect);
        painter.image(
            image.texture.id(),
            full,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    }
}

fn clamp_pan(pan: Vec2, image: Vec2, viewport: Vec2) -> Vec2 {
    let overhang = ((image - viewport) * 0.5).max(Vec2::ZERO);
    pan.clamp(-overhang, overhang)
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    let Some(mut v) = app.viewer.take() else {
        return;
    };
    let c = palette(ctx);
    let frame = Frame::new()
        .fill(c.panel)
        .inner_margin(12)
        .corner_radius(16);
    let mut close = false;
    let mut go = false;
    let response = Modal::new(Id::new("image-viewer"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(184))
        .show(ctx, |ui| {
            let size = (ctx.screen_rect().size() - vec2(68., 68.)).max(vec2(400., 160.));
            ui.set_width(size.x);
            ui.spacing_mut().item_spacing = vec2(5., 6.);
            let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            let mut back = key(Key::ArrowLeft);
            let mut next = key(Key::ArrowRight);
            ui.horizontal(|ui| {
                if v.items.len() > 1 {
                    back |= ui
                        .add_enabled_ui(v.index > 0, |ui| {
                            tool(ui, icon::CARET_LEFT, "Назад · ←", c.muted)
                        })
                        .inner
                        .clicked();
                    ui.label(small(format!("{} / {}", v.index + 1, v.items.len())).color(c.muted));
                    next |= ui
                        .add_enabled_ui(
                            v.index + 1 < v.items.len() || (v.gallery && app.gallery.more),
                            |ui| tool(ui, icon::CARET_RIGHT, "Вперёд · →", c.muted),
                        )
                        .inner
                        .clicked();
                }
                let width = ui.available_width() - if v.gallery { 202. } else { 86. };
                let name = &v.items[v.index].file.name;
                ui.add_sized(
                    [width, 32.],
                    Label::new(bold(name, 15.).color(c.ink)).truncate(),
                )
                .on_hover_text(name);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = tool(ui, icon::X, "Закрыть · Esc", c.muted).clicked();
                    let item = &v.items[v.index];
                    let target = crate::store::links::Target::File(item.entry_id, item.position);
                    if app.links.get(target).is_some()
                        && tool(ui, icon::LINK, "Ссылки и обратные ссылки", c.muted).clicked()
                    {
                        links::show(ctx, target);
                    }
                    if v.gallery {
                        go = compact_button(ui, "К записи").clicked();
                    }
                });
            });
            if next && v.gallery && v.index + 1 == v.items.len() && app.gallery.more {
                app.gallery.limit += gallery::PAGE;
                app.gallery.dirty = true;
                app.refresh_gallery();
                if app.gallery.items.len() > v.items.len() {
                    v.items = app.gallery.items.clone();
                }
            }
            if back || next {
                v.step(if back { -1 } else { 1 });
            }
            let path = &v.items[v.index].file.path;
            match v.cache.load(ctx, path) {
                Some(Some(image)) => v.canvas(ui, vec2(size.x, size.y - 80.), &image, c),
                state => {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(size.x, size.y - 38.), Sense::hover());
                    ui.painter().rect_filled(rect, 10, c.pale);
                    if state.is_none() {
                        Spinner::new()
                            .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(28.)));
                    } else {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "Не удалось открыть изображение. Файл повреждён или слишком большой.",
                            FontId::proportional(14.),
                            c.muted,
                        );
                    }
                }
            }
        });
    if go {
        app.open_parent_note(v.items[v.index].entry_id, app.gallery.archive);
    } else if !close && !response.should_close() {
        app.viewer = Some(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pan_stops_at_edges_and_recenters_when_zooming_out() {
        let viewport = vec2(800., 600.);
        assert_eq!(
            clamp_pan(vec2(999., -400.), vec2(1200., 800.), viewport),
            vec2(200., -100.)
        );
        assert_eq!(
            clamp_pan(vec2(150., 40.), vec2(300., 600.), viewport),
            Vec2::ZERO
        );
    }
}
