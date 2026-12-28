//! Keep egui's selection, cursor and layout. Replace only visible, horizontal
//! glyph quads, in their original paint order, with native LCD masks.
mod atlas;
mod gpu;
mod raster;

use atlas::Atlas;
use eframe::egui::{
    epaint::{mutex::Mutex, TextShape},
    *,
};
use gpu::Pipeline;
use raster::Raster;
use stash::typography::Smoothing;
use std::{
    collections::HashMap,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) struct Renderer(Arc<Pipeline>);

impl Renderer {
    pub(crate) fn destroy(self, gl: &eframe::glow::Context) {
        self.0.destroy(gl);
    }
}

pub(crate) fn install(cc: &eframe::CreationContext<'_>) -> Option<Renderer> {
    let pipeline = Arc::new(Pipeline::new(cc.gl.as_deref()?)?);
    let renderer = Renderer(pipeline.clone());
    let state = Mutex::new(State::default());
    cc.egui_ctx.on_end_pass(
        "windows-text",
        Arc::new(move |ctx| {
            let using = state.lock().paint(ctx, &pipeline);
            let id = status_id(ctx);
            if using != active(ctx) {
                ctx.data_mut(|d| d.insert_temp(id, using));
                ctx.request_repaint();
            }
        }),
    );
    Some(renderer)
}

fn status_id(ctx: &Context) -> Id {
    Id::new(("windows-text", ctx.viewport_id()))
}

pub(super) fn active(ctx: &Context) -> bool {
    let id = status_id(ctx);
    ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
}

#[derive(Default)]
struct State {
    displays: HashMap<isize, Display>,
}

#[derive(Default)]
struct Display {
    atlas: Option<Atlas>,
    checked: Option<Instant>,
}

impl State {
    fn paint(&mut self, ctx: &Context, pipeline: &Arc<Pipeline>) -> bool {
        if super::fonts::current(ctx).smoothing != Smoothing::ClearType {
            self.displays.clear();
            return false;
        }
        let monitor = monitor(ctx);
        // The first pass of a new viewport may not have screen coordinates.
        if monitor != 0 {
            self.displays.remove(&0);
        }
        if self.displays.len() >= 2 && !self.displays.contains_key(&monitor) {
            self.displays.clear();
        }
        let display = self.displays.entry(monitor).or_default();
        // Re-read the user's settings after running the Windows tuner. Only
        // poll on draws, never wake the application for this.
        let poll = display
            .checked
            .is_none_or(|last| last.elapsed() > Duration::from_secs(2));
        if poll {
            display.checked = Some(Instant::now());
        }
        let refresh = match &display.atlas {
            None => poll,
            Some(atlas) => atlas.stale(ctx) || (poll && !atlas.matches_display(monitor)),
        };
        if refresh {
            display.atlas = Raster::new(monitor).and_then(|r| Atlas::new(ctx, r));
        }
        let Some(atlas) = &mut display.atlas else {
            return false;
        };
        let frame = FrameInfo {
            screen: ctx.screen_rect(),
            dpi: ctx.pixels_per_point(),
            font_size: ctx.fonts(|f| f.font_image_size()).map(|v| v as f32),
        };
        let layers = ctx.memory(|m| {
            m.layer_ids()
                .chain([LayerId::background(), LayerId::debug()])
                .filter(|id| !m.to_global.contains_key(id))
                .collect::<Vec<_>>()
        });
        let mut drawn = false;
        ctx.graphics_mut(|graphics| {
            for layer in layers {
                let Some(list) = graphics.get_mut(layer) else {
                    continue;
                };
                for i in 0..list.next_idx().0 {
                    list.mutate_shape(layers::ShapeIdx(i), |item| {
                        let Shape::Text(text) = &item.shape else {
                            return;
                        };
                        let clip = frame.screen.intersect(item.clip_rect);
                        if let Some(batch) = frame.batch(text, clip, atlas) {
                            item.shape =
                                batch.into_shape(frame.screen, pipeline.clone(), atlas.texture());
                            drawn = true;
                        }
                    });
                }
            }
        });
        drawn
    }
}

fn monitor(ctx: &Context) -> isize {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST},
    };
    ctx.input(|input| {
        let Some(rect) = input.viewport().outer_rect else {
            return 0;
        };
        let p = rect.center() * input.pixels_per_point();
        let point = POINT {
            x: p.x.round() as i32,
            y: p.y.round() as i32,
        };
        // MonitorFromPoint returns a borrowed handle. No display settings change.
        unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) as isize }
    })
}

struct FrameInfo {
    screen: Rect,
    dpi: f32,
    font_size: [f32; 2],
}

#[derive(Default)]
struct Batch {
    before: Mesh,
    after: Mesh,
    vertices: Vec<[f32; 4]>,
    runs: Vec<(Color32, Range<i32>)>,
}

impl Batch {
    fn push(&mut self, tile: atlas::Tile, origin: Pos2, color: Color32) {
        let start = self.vertices.len() as i32;
        let pos = Rect::from_min_size(origin + tile.offset, tile.size);
        let uv = tile.uv;
        let tl = [pos.left(), pos.top(), uv.left(), uv.top()];
        let tr = [pos.right(), pos.top(), uv.right(), uv.top()];
        let bl = [pos.left(), pos.bottom(), uv.left(), uv.bottom()];
        let br = [pos.right(), pos.bottom(), uv.right(), uv.bottom()];
        self.vertices.extend([tl, tr, bl, bl, tr, br]);
        if let Some((last, range)) = self.runs.last_mut() {
            if *last == color {
                range.end += 6;
                return;
            }
        }
        self.runs.push((color, start..start + 6));
    }

    fn into_shape(self, screen: Rect, pipeline: Arc<Pipeline>, texture: TextureId) -> Shape {
        let Self {
            before,
            after,
            vertices,
            runs,
        } = self;
        let callback = Shape::Callback(PaintCallback {
            rect: screen,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |info, painter| {
                pipeline.paint(painter, info.screen_size_px, texture, &vertices, &runs);
            })),
        });
        if before.is_empty() && after.is_empty() {
            return callback;
        }
        let mut shapes = Vec::with_capacity(3);
        if !before.is_empty() {
            shapes.push(Shape::mesh(before));
        }
        shapes.push(callback);
        if !after.is_empty() {
            shapes.push(Shape::mesh(after));
        }
        Shape::Vec(shapes)
    }
}

fn ink(text: &TextShape, color: Color32, glyph: bool) -> Color32 {
    let mut c = if glyph {
        text.override_text_color.unwrap_or(color)
    } else {
        color
    };
    if c == Color32::PLACEHOLDER {
        c = text.fallback_color;
    }
    c.gamma_multiply(text.opacity_factor)
}

fn opaque(c: Color32) -> Color32 {
    if c.a() == 255 {
        return c;
    }
    let expand = |x: u8| (f32::from(x) * 255. / f32::from(c.a())).round() as u8;
    Color32::from_rgb(expand(c.r()), expand(c.g()), expand(c.b()))
}

impl FrameInfo {
    fn batch(&self, text: &TextShape, clip: Rect, atlas: &mut Atlas) -> Option<Batch> {
        let dpi = self.dpi;
        if text.angle != 0.
            || text.opacity_factor <= 0.
            || text.galley.pixels_per_point != dpi
            || text.underline != Stroke::NONE
            || !clip.is_positive()
        {
            return None;
        }
        let origin = pos2((text.pos.x * dpi).round(), (text.pos.y * dpi).round());
        let local = clip.translate(-origin.to_vec2() / dpi).expand(2.);
        let mut batch = Batch::default();
        let copy_vertex = |mut v: epaint::Vertex, glyph: bool| {
            v.pos += origin.to_vec2() / dpi;
            v.uv.x /= self.font_size[0];
            v.uv.y /= self.font_size[1];
            v.color = ink(text, v.color, glyph);
            v
        };
        for row in &text.galley.rows {
            let visuals = &row.visuals;
            if !visuals.mesh_bounds.intersects(local) {
                continue;
            }
            let mesh = &visuals.mesh;
            let range = &visuals.glyph_vertex_range;
            // Selection quads are appended to the vertex buffer but their
            // indices precede the glyphs. Keep both backgrounds and lines.
            if range.len() != mesh.vertices.len() {
                let mut seen_glyph = false;
                for tri in mesh.indices.as_chunks::<3>().0 {
                    if range.contains(&(tri[0] as usize)) {
                        seen_glyph = true;
                        continue;
                    }
                    let out = if seen_glyph {
                        &mut batch.after
                    } else {
                        &mut batch.before
                    };
                    for &idx in tri {
                        out.indices.push(out.vertices.len() as u32);
                        out.vertices
                            .push(copy_vertex(*mesh.vertices.get(idx as usize)?, false));
                    }
                }
            }
            let (quads, remainder) = mesh.vertices.get(range.clone())?.as_chunks::<4>();
            let mut quads = quads.iter();
            for g in row.glyphs.iter().filter(|g| !g.uv_rect.is_nothing()) {
                let quad = quads.next()?;
                if !Rect::from_two_pos(quad[0].pos, quad[3].pos).intersects(local) {
                    continue;
                }
                let format = &text
                    .galley
                    .job
                    .sections
                    .get(g.section_index as usize)?
                    .format;
                let color = ink(text, quad[0].color, true);
                if color.a() == 0 {
                    continue;
                }
                if !format.italics {
                    if let Some(tile) = atlas.glyph(&format.font_id, g.chr, dpi, opaque(color)) {
                        let baseline =
                            origin + vec2((g.pos.x * dpi).round(), (g.pos.y * dpi).round());
                        batch.push(tile, baseline, color);
                        continue;
                    }
                }
                // Synthetic italics, private icons and unavailable characters
                // stay in the normal, grayscale egui atlas.
                let out = &mut batch.before;
                let i = out.vertices.len() as u32;
                out.vertices
                    .extend(quad.iter().map(|v| copy_vertex(*v, true)));
                out.add_triangle(i, i + 1, i + 2);
                out.add_triangle(i + 2, i + 1, i + 3);
            }
            if quads.next().is_some() || !remainder.is_empty() {
                return None;
            }
        }
        (!batch.vertices.is_empty()).then_some(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::text::LayoutJob;

    #[test]
    fn native_quads_reuse_masks_keep_decorations_and_leave_layout_intact() {
        for dpi in [1., 1.25, 1.5, 2.] {
            let ctx = Context::default();
            crate::ui::setup(&ctx);
            let mut input = RawInput::default();
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(dpi);
            let _ = ctx.run(input, |ctx| {
                let mut job = LayoutJob::default();
                let red = Color32::from_rgb(201, 35, 45);
                let ink = TextFormat {
                    font_id: FontId::proportional(16.),
                    color: red,
                    background: Color32::YELLOW,
                    strikethrough: Stroke::new(1.0_f32, red),
                    ..Default::default()
                };
                job.append("А А", 0., ink.clone());
                job.append(
                    "b",
                    0.,
                    TextFormat {
                        font_id: FontId::monospace(14.),
                        color: Color32::BLACK,
                        ..Default::default()
                    },
                );
                job.append(
                    "И",
                    0.,
                    TextFormat {
                        italics: true,
                        ..ink
                    },
                );
                let galley = ctx.fonts(|f| f.layout_job(job));
                let mut shape = TextShape::new(pos2(2.7, 4.3), galley, Color32::WHITE);
                let original = shape.galley.as_ref().clone();
                let frame = FrameInfo {
                    screen: ctx.screen_rect(),
                    dpi,
                    font_size: ctx.fonts(|f| f.font_image_size()).map(|v| v as f32),
                };
                let mut atlas = Atlas::new(ctx, Raster::for_test().unwrap()).unwrap();
                let batch = frame.batch(&shape, frame.screen, &mut atlas).unwrap();
                assert_eq!(batch.runs, vec![(red, 0..12), (Color32::BLACK, 12..18)]);
                assert!(batch.before.is_valid() && batch.before.vertices.len() > 4);
                assert!(batch.after.is_valid() && !batch.after.is_empty());
                assert_eq!(&batch.vertices[0][2..], &batch.vertices[6][2..]);
                assert!(batch.vertices.iter().all(|[x, y, u, v]| x.fract() == 0.
                    && y.fract() == 0.
                    && (0.0..=1.).contains(u)
                    && (0.0..=1.).contains(v)));
                assert!(frame.batch(&shape, Rect::NOTHING, &mut atlas).is_none());
                shape.angle = 1.;
                assert!(frame.batch(&shape, frame.screen, &mut atlas).is_none());
                shape.angle = 0.;
                shape.override_text_color = Some(Color32::WHITE);
                shape.opacity_factor = 0.5;
                let fade = frame.batch(&shape, frame.screen, &mut atlas).unwrap();
                assert_eq!(fade.runs, vec![(Color32::WHITE.gamma_multiply(0.5), 0..18)]);
                assert_eq!(*shape.galley, original);
                assert!(!atlas.stale(ctx));
            });
        }
    }
}
