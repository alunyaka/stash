//! DirectWrite returns three independent coverages. A single alpha channel
//! would tint the edges when the foreground or background changes.
use eframe::{
    egui::{Color32, TextureId},
    egui_glow::Painter,
    glow::{self, HasContext as _},
};
use std::ops::Range;

const VERTEX: &str = r#"
in vec4 vertex;
uniform vec2 screen;
out vec2 uv;
void main() {
    uv = vertex.zw;
    gl_Position = vec4(vertex.xy / screen * vec2(2., -2.) + vec2(-1., 1.), 0., 1.);
}
"#;

const FRAGMENT: &str = r#"
in vec2 uv;
uniform sampler2D atlas;
uniform float opacity;
out vec4 result;
void main() {
    vec3 mask = texture(atlas, uv).rgb;
#ifdef SRGB_ATLAS
    // Undo the automatic sRGB decode. The atlas stores coverage, not light.
    mask = mix(1.055 * pow(mask, vec3(1.0 / 2.4)) - 0.055, 12.92 * mask,
               lessThanEqual(mask, vec3(0.0031308)));
#endif
    result = vec4(mask * opacity, 1.);
}
"#;

pub(super) struct Pipeline {
    program: glow::Program,
    vao: glow::VertexArray,
    buffer: glow::Buffer,
    screen: glow::UniformLocation,
    opacity: glow::UniformLocation,
}

impl Pipeline {
    pub(super) fn new(gl: &glow::Context) -> Option<Self> {
        if gl.version().major < 3 {
            return None;
        }
        let es = gl.version().is_embedded;
        let version = if es {
            "#version 300 es\nprecision highp float;\nprecision highp sampler2D;\n"
        } else {
            "#version 130\n"
        };
        // Mirror egui_glow 0.31 Painter::new's texture format selection.
        let srgb = es || gl.supported_extensions().iter().any(|e| e.contains("sRGB"));
        let define = if srgb { "#define SRGB_ATLAS\n" } else { "" };
        // SAFETY: eframe has made this context current for app creation.
        unsafe {
            let program = gl.create_program().ok()?;
            let pipeline = (|| {
                for (kind, source) in [
                    (glow::VERTEX_SHADER, VERTEX),
                    (glow::FRAGMENT_SHADER, FRAGMENT),
                ] {
                    let shader = gl.create_shader(kind).ok()?;
                    gl.shader_source(shader, &format!("{version}{define}{source}"));
                    gl.compile_shader(shader);
                    gl.attach_shader(program, shader);
                    // Attached shaders stay alive until the program is deleted.
                    gl.delete_shader(shader);
                }
                gl.bind_attrib_location(program, 0, "vertex");
                gl.link_program(program);
                if !gl.get_program_link_status(program) {
                    return None;
                }
                let screen = gl.get_uniform_location(program, "screen")?;
                let opacity = gl.get_uniform_location(program, "opacity")?;
                let vao = gl.create_vertex_array().ok()?;
                let Ok(buffer) = gl.create_buffer() else {
                    gl.delete_vertex_array(vao);
                    return None;
                };
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                gl.vertex_attrib_pointer_f32(0, 4, glow::FLOAT, false, 0, 0);
                gl.enable_vertex_attrib_array(0);
                gl.bind_vertex_array(None);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
                Some(Self {
                    program,
                    vao,
                    buffer,
                    screen,
                    opacity,
                })
            })();
            if pipeline.is_none() {
                gl.delete_program(program);
            }
            pipeline
        }
    }

    pub(super) fn destroy(&self, gl: &glow::Context) {
        // SAFETY: called once on app exit with the same context current.
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.buffer);
            gl.delete_program(self.program);
        }
    }

    pub(super) fn paint(
        &self,
        painter: &Painter,
        [width, height]: [u32; 2],
        texture: TextureId,
        vertices: &[[f32; 4]],
        runs: &[(Color32, Range<i32>)],
    ) {
        let Some(atlas) = painter.texture(texture) else {
            return;
        };
        let gl = painter.gl();
        // SAFETY: egui_glow invokes callbacks with its context current, scissor
        // and blending enabled, and restores the painting state afterwards.
        unsafe {
            gl.viewport(0, 0, width as i32, height as i32);
            gl.use_program(Some(self.program));
            gl.uniform_2_f32(Some(&self.screen), width as f32, height as f32);
            gl.active_texture(glow::TEXTURE0); // sampler uniforms default to 0
            gl.bind_texture(glow::TEXTURE_2D, Some(atlas));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffer));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(vertices),
                glow::STREAM_DRAW,
            );
            // Per channel: coverage * ink + (1 - coverage) * background.
            // Keep the existing alpha of the opaque window.
            gl.blend_func_separate(
                glow::CONSTANT_COLOR,
                glow::ONE_MINUS_SRC_COLOR,
                glow::ZERO,
                glow::ONE,
            );
            for (color, range) in runs {
                if color.a() == 0
                    || range.is_empty()
                    || range.start < 0
                    || range.end as usize > vertices.len()
                {
                    continue;
                }
                let [r, g, b, a] = color.to_array().map(f32::from);
                gl.blend_color(r / a, g / a, b / a, 1.);
                gl.uniform_1_f32(Some(&self.opacity), a / 255.);
                gl.draw_arrays(glow::TRIANGLES, range.start, range.end - range.start);
            }
            gl.blend_color(0., 0., 0., 0.);
        }
    }
}
