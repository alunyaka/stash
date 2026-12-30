//! A photo occupies a real line in the editable document. Keep its geometry
//! separate from the token, including while the import changes its file path.
use super::*;

pub(in crate::ui) struct EditorImages<'a> {
    pub originals: &'a [Attachment],
    pub tail: &'a [usize],
    pub cache: thumbnails::ReaderImages<'a>,
    pub action: &'a mut std::io::Result<Option<(usize, Action)>>,
    #[cfg(windows)]
    pub ocr: &'a mut dyn FnMut(&mut Ui, usize),
}

impl Inline<'_, '_> {
    pub(super) fn originals(&self) -> &[Attachment] {
        self.images.as_ref().map_or(&[], |v| v.originals)
    }

    pub(super) fn photo_size(&self, ui: &Ui, key: Id, index: usize, width: f32) -> Vec2 {
        let original = original(&self.draft_files[index], self.originals(), index)
            .map(|i| &self.originals()[i]);
        let (source, pending) = ui.data(|d| {
            let source = original
                .and_then(|file| d.get_temp::<Vec2>(Id::new(("picture-dimensions", &file.path))))
                .or_else(|| d.get_temp::<Vec2>(key.with("pixels")))
                .unwrap_or(vec2(400., 220.));
            (source, d.get_temp::<u8>(key.with("resize")))
        });
        displayed_size(
            source,
            width,
            pending.or_else(|| original.and_then(|file| file.width_pct)),
        )
    }

    pub(super) fn paint_photo(
        &mut self,
        ui: &mut Ui,
        painter: &Painter,
        key: Id,
        index: usize,
        area: Rect,
        selected: bool,
    ) {
        let c = palette(ui.ctx());
        let input = &self.draft_files[index];
        let saved = original(&self.draft_files[index], self.originals(), index);
        let size = self.photo_size(ui, key, index, area.width());
        let rect = Rect::from_min_size(area.min, size);
        let image = if let (Some(images), Some(i)) = (&mut self.images, saved) {
            images.cache.load(ui.ctx(), &images.originals[i].path)
        } else {
            self.previews.photo(ui.ctx(), index, input)
        };
        if let Some(Some(image)) = image {
            let [w, h] = image.pixels;
            let pixels = vec2(w as f32, h as f32);
            let dimensions =
                saved.map(|i| Id::new(("picture-dimensions", &self.originals()[i].path)));
            let changed = ui.data_mut(|d| {
                let changed = d.get_temp::<Vec2>(key.with("pixels")) != Some(pixels);
                if changed {
                    d.insert_temp(key.with("pixels"), pixels);
                }
                if let Some(id) = dimensions {
                    d.insert_temp(id, pixels);
                }
                changed
            });
            if changed {
                ui.ctx().request_repaint();
            }
            // On the first decoded frame the row may still be a placeholder.
            // Fit within it rather than distorting the photo for one frame.
            let fit = (rect.size() / pixels).min_elem();
            let photo = Rect::from_min_size(rect.min, pixels * fit);
            painter.add(
                epaint::RectShape::filled(photo, 10, Color32::WHITE).with_texture(
                    image.texture.id(),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                ),
            );
        } else {
            let fallback = name(input, self.originals(), index);
            painter.rect_filled(rect, 10, c.pale);
            let glyph = if image.is_some() {
                icon::IMAGE_BROKEN
            } else {
                icon::IMAGE
            };
            controls::glyph(painter, rect.center() - vec2(0., 13.), glyph, 24., c.muted);
            let line = Rect::from_center_size(
                rect.center() + vec2(0., 15.),
                vec2((rect.width() - 24.).max(1.), 22.),
            );
            list::line(painter, line, &fallback, FontId::proportional(14.), c.muted);
        }
        if selected {
            painter.rect_stroke(rect, 10, Stroke::new(2_f32, c.accent), StrokeKind::Inside);
        }
        if let (Some(images), Some(i)) = (&mut self.images, saved) {
            let file = &images.originals[i];
            let (response, clicked) = image_controls(
                ui,
                file,
                key,
                rect,
                area.width(),
                rect.width() >= 28. && rect.height() >= 42.,
            );
            let menu = image_menu(&response, file, true, false, |_ui| {
                #[cfg(windows)]
                (images.ocr)(_ui, i);
            });
            match menu.map(|action| action.or(clicked)) {
                Ok(Some(action)) => *images.action = Ok(Some((i, action))),
                Err(err) => *images.action = Err(err),
                Ok(None) => {}
            }
        }
        // Keep the remove target inside the reserved line even for a tiny icon.
        let buttons =
            Rect::from_min_size(area.min, rect.size().max(Vec2::splat(42.)).min(area.size()));
        let close = close_button(ui, key, buttons, true);
        if ui.rect_contains_pointer(rect) || close.hovered() || close.has_focus() || selected {
            paint_close(painter, &close);
        }
        if close.clicked() {
            self.remove = Some(index);
        }
    }
}
