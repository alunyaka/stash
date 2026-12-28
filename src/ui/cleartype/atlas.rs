//! One bounded, nearest-neighbor RGB atlas per display. Fonts and masks are
//! created lazily; a cache reset must never overwrite an in-flight draw.
use super::raster::{Face, Mask, Raster};
use eframe::egui::{emath::GuiRounding, *};
use std::{collections::HashMap, sync::Arc};

const SIDE: usize = 1024;

#[derive(Clone, Copy)]
pub(super) struct Tile {
    pub offset: Vec2,
    pub size: Vec2,
    pub uv: Rect,
}

struct NativeFont {
    face: Face,
    ascent: f32,
    descent: f32,
    tweak: epaint::text::FontTweak,
    glyphs: HashMap<(char, u32, Color32), Option<Tile>>,
}

impl NativeFont {
    fn new(raster: &Raster, data: &FontData) -> Option<Self> {
        let metrics = ttf_parser::Face::parse(&data.font, data.index).ok()?;
        let em = f32::from(metrics.units_per_em());
        let ascent = f32::from(metrics.ascender()) / em;
        let descent = f32::from(metrics.descender()) / em;
        if ascent <= descent {
            return None;
        }
        Some(Self {
            face: raster.face(data)?,
            ascent,
            descent,
            tweak: data.tweak,
            glyphs: HashMap::new(),
        })
    }

    // epaint 0.31 rounds the scaled ascender-to-descender height in
    // physical pixels. DirectWrite takes an em size instead.
    fn metrics(&self, points: f32, dpi: f32) -> (f32, f32) {
        let ratio = self.ascent - self.descent;
        let scale = self.tweak.scale;
        let height = (self.ascent * points).round_ui() + (self.descent * points).round_ui();
        let down = (points * ratio * scale * self.tweak.y_offset_factor + self.tweak.y_offset)
            .round_ui()
            - (1. - scale) * 0.5 * height;
        (
            (dpi * points * ratio * scale).round() / ratio,
            (dpi * down).round(),
        )
    }
}

struct Sheet {
    texture: TextureHandle,
    x: usize,
    y: usize,
    row: usize,
    full: bool,
}

impl Sheet {
    fn insert(&mut self, mask: Mask) -> Option<Tile> {
        let Mask {
            left,
            top,
            width,
            height,
            rgb,
        } = mask;
        if width > SIDE || height > SIDE {
            return None;
        }
        if self.x + width > SIDE {
            self.x = 0;
            self.y += self.row;
            self.row = 0;
        }
        if self.y + height > SIDE {
            self.full = true;
            return None;
        }
        let pixels = rgb
            .into_iter()
            .map(|[r, g, b]| Color32::from_rgb(r, g, b))
            .collect();
        self.texture.set_partial(
            [self.x, self.y],
            ColorImage {
                size: [width, height],
                pixels,
            },
            TextureOptions::NEAREST,
        );
        let size = vec2(width as f32, height as f32);
        let uv = Rect::from_min_size(
            pos2(self.x as f32, self.y as f32) / SIDE as f32,
            size / SIDE as f32,
        );
        self.x += width;
        self.row = self.row.max(height);
        Some(Tile {
            offset: vec2(left as f32, top as f32),
            size,
            uv,
        })
    }
}

pub(super) struct Atlas {
    definitions: FontDefinitions,
    fonts: HashMap<FontFamily, Option<NativeFont>>,
    sheet: Sheet,
    raster: Raster,
}

impl Atlas {
    pub fn new(ctx: &Context, raster: Raster) -> Option<Self> {
        if ctx.input(|i| i.max_texture_side) < SIDE {
            return None;
        }
        let definitions = ctx.fonts(|f| f.lock().fonts.definitions().clone());
        let texture = ctx.load_texture(
            "DirectWrite",
            ColorImage::new([SIDE; 2], Color32::BLACK),
            TextureOptions::NEAREST,
        );
        Some(Self {
            definitions,
            fonts: HashMap::new(),
            raster,
            sheet: Sheet {
                texture,
                x: 0,
                y: 0,
                row: 0,
                full: false,
            },
        })
    }

    pub fn matches_display(&self, monitor: isize) -> bool {
        self.raster.matches_display(monitor)
    }

    pub fn stale(&self, ctx: &Context) -> bool {
        self.sheet.full
            || ctx.fonts(|f| {
                let lock = f.lock();
                let now = lock.fonts.definitions();
                now.families != self.definitions.families
                    || self.definitions.font_data.iter().any(|(name, data)| {
                        now.font_data
                            .get(name)
                            .is_none_or(|d| !Arc::ptr_eq(data, d))
                    })
            })
    }

    pub fn texture(&self) -> TextureId {
        self.sheet.texture.id()
    }

    pub fn glyph(&mut self, id: &FontId, ch: char, dpi: f32, color: Color32) -> Option<Tile> {
        // Never substitute a different fallback face or a symbol font. A
        // missing primary glyph continues through the original egui mesh.
        if ('\u{e000}'..='\u{f8ff}').contains(&ch) || ch.is_control() {
            return None;
        }
        let family = &id.family;
        if !self.fonts.contains_key(family) {
            let font = self.definitions.families.get(family)?.first()?;
            let data = self.definitions.font_data.get(font)?;
            self.fonts
                .insert(family.clone(), NativeFont::new(&self.raster, data));
        }
        let font = self.fonts.get_mut(family)?.as_mut()?;
        let (em, down) = font.metrics(id.size, dpi);
        let key = (ch, em.to_bits(), color);
        // Bound the negative cache too (e.g. long runs of unsupported scripts).
        if font.glyphs.len() > 16_384 {
            self.sheet.full = true;
        }
        let mut tile = *font.glyphs.entry(key).or_insert_with(|| {
            if self.sheet.full {
                return None;
            }
            let mask = self.raster.glyph(&font.face, ch, em, color)?;
            self.sheet.insert(mask)
        });
        if let Some(t) = &mut tile {
            t.offset.y += down;
        }
        tile
    }
}
