//! Turns a decoded picture into what is on the screen: its three planes become red, green and blue,
//! upright and as large as it is shown. The graphics chip does it, right before the window is
//! drawn. Where there is none, as in tests, the processor does.

use std::num::NonZeroU32;

use anyhow::{Context as _, ensure};
use glow::{HasContext as _, PixelUnpackData};
use porcelain_video::{Facts, Light, Look};
use slint::{BorrowedOpenGLTextureBuilder, GraphicsAPI, Image, Rgba8Pixel};

use super::player::Frame;
use crate::viewer::Pixels;

const CORNERS: &str = "attribute vec2 corner; varying vec2 at;
void main() { at = corner * 0.5 + 0.5; gl_Position = vec4(corner, 0.0, 1.0); }";

/// The same as `Look::onto_screen`. Four looks at each picture, so that one that is much larger than
/// the window stays calm.
const COLORS: &str = "precision highp float;
varying vec2 at;
uniform sampler2D planes[3];
uniform mat3 turn; uniform vec2 apart; uniform vec4 mix_r, mix_g, mix_b; uniform vec2 number;
uniform int light; uniform bool wide; uniform vec3 paper;
float one(sampler2D plane, vec2 at) { return dot(texture2D(plane, at).ra, number); }
vec3 look(vec2 at) {
    vec4 all = vec4(one(planes[0], at), one(planes[1], at), one(planes[2], at), 1.0);
    return vec3(dot(mix_r, all), dot(mix_g, all), dot(mix_b, all));
}
void main() {
    vec2 here = (turn * vec3(at, 1.0)).xy;
    vec3 c = 0.25 * (look(here + apart) + look(here - apart)
        + look(here + vec2(apart.x, -apart.y)) + look(here + vec2(-apart.x, apart.y)));
    c = clamp(c, 0.0, 1.0);
    if (light != 0 || wide) {
        if (light == 1) {
            vec3 v = pow(c, vec3(1.0 / 78.84375));
            v = max(v - 0.8359375, 0.0) / (18.8515625 - 18.6875 * v);
            c = pow(v, vec3(1.0 / 0.1593017578)) * 10000.0 / paper.x;
        } else if (light == 2) {
            vec3 low = c * c / 3.0;
            vec3 high = (exp((c - 0.5599107295) / 0.17883277) + 0.28466892) / 12.0;
            c = mix(low, high, vec3(greaterThan(c, vec3(0.5))));
            float bright = max(dot(c, vec3(0.2627, 0.678, 0.0593)), 1e-6);
            c *= paper.y * pow(bright, 0.2) / paper.x;
        } else {
            c = pow(c, vec3(2.2));
        }
        if (wide) {
            c = max(vec3(dot(c, vec3(1.6605, -0.5876, -0.0728)), dot(c, vec3(-0.1246, 1.1329, -0.0083)),
                dot(c, vec3(-0.0182, -0.1006, 1.1187))), 0.0);
        }
        float most = max(c.r, max(c.g, c.b));
        if (light != 0 && most > paper.z) {
            float end = paper.y / paper.x;
            float far = min((most - paper.z) / (end - paper.z), 1.0);
            float soft = (1.0 - paper.z) / (end - 1.0);
            c *= (paper.z + (1.0 - paper.z) * far * (1.0 + soft) / (far + soft)) / most;
        }
        c = pow(clamp(c, 0.0, 1.0), vec3(1.0 / 2.2));
    }
    gl_FragColor = vec4(c, 1.0);
}";

/// Where a point of the shown picture is in the one in memory: each row is a number of x, y and 1.
fn turned(turn: u8) -> [[f32; 3]; 2] {
    match turn % 4 {
        0 => [[1., 0., 0.], [0., 1., 0.]],
        1 => [[0., 1., 0.], [-1., 0., 1.]],
        2 => [[-1., 0., 1.], [0., -1., 1.]],
        _ => [[0., -1., 1.], [1., 0., 0.]],
    }
}

/// How the numbers of a plane go to the graphics chip.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Eight,
    /// Ten bits in a number of sixteen, which not every chip knows.
    Sixteen,
    /// The same as two bytes. What lies between two pixels can't be asked for then: the chip would
    /// round each byte.
    Two,
}

const R16: u32 = 0x822A;

impl Kind {
    /// What the chip calls it: how it keeps it, how it comes, and in which steps.
    fn names(self) -> (u32, u32, u32) {
        match self {
            Self::Eight => (glow::LUMINANCE, glow::LUMINANCE, glow::UNSIGNED_BYTE),
            Self::Sixteen => (R16, glow::RED, glow::UNSIGNED_SHORT),
            Self::Two => (
                glow::LUMINANCE_ALPHA,
                glow::LUMINANCE_ALPHA,
                glow::UNSIGNED_BYTE,
            ),
        }
    }
    /// What the shader calls `number`: how much the first and the second byte count.
    fn number(self) -> (f32, f32) {
        match self {
            Self::Eight => (1., 0.),
            Self::Sixteen => (65535. / 1023., 0.),
            Self::Two => (255. / 1023., 255. * 256. / 1023.),
        }
    }
}

pub struct Canvas {
    gl: glow::Context,
    program: glow::Program,
    corners: glow::Buffer,
    planes: [glow::Texture; 3],
    /// What the planes have room for now.
    room: Option<(u32, u32, Kind)>,
    has_sixteen: bool,
    target: glow::Framebuffer,
    shown: Option<(glow::Texture, (u32, u32))>,
}

/// What was set before, which whoever draws next may count on.
struct Before {
    target: Option<glow::Framebuffer>,
    program: Option<glow::Program>,
    buffer: Option<glow::Buffer>,
    texture: Option<glow::Texture>,
    active: i32,
    view: [i32; 4],
    align: i32,
    on: Vec<(u32, bool)>,
}

impl Before {
    unsafe fn new(gl: &glow::Context) -> Self {
        // SAFETY: only asks, in the context that is current.
        unsafe {
            let mut view = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut view);
            let switches = [glow::BLEND, glow::SCISSOR_TEST, glow::CULL_FACE];
            let switches = switches.into_iter().chain([glow::STENCIL_TEST]);
            Self {
                target: gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING),
                program: gl.get_parameter_program(glow::CURRENT_PROGRAM),
                buffer: gl.get_parameter_buffer(glow::ARRAY_BUFFER_BINDING),
                texture: gl.get_parameter_texture(glow::TEXTURE_BINDING_2D),
                active: gl.get_parameter_i32(glow::ACTIVE_TEXTURE),
                view,
                align: gl.get_parameter_i32(glow::UNPACK_ALIGNMENT),
                on: switches.map(|what| (what, gl.is_enabled(what))).collect(),
            }
        }
    }
    unsafe fn again(self, gl: &glow::Context) {
        // SAFETY: all of it was set just before.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.target);
            gl.use_program(self.program);
            gl.bind_buffer(glow::ARRAY_BUFFER, self.buffer);
            gl.active_texture(self.active as u32);
            gl.bind_texture(glow::TEXTURE_2D, self.texture);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, self.align);
            let [x, y, wide, high] = self.view;
            gl.viewport(x, y, wide, high);
            for (what, on) in self.on {
                if on {
                    gl.enable(what);
                }
            }
        }
    }
}

impl Canvas {
    pub fn new(api: &GraphicsAPI<'_>) -> anyhow::Result<Self> {
        let GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
            anyhow::bail!("this isn't OpenGL");
        };
        // SAFETY: Slint calls this while its context is current, and it stays the same one.
        unsafe {
            let gl = glow::Context::from_loader_function_cstr(|name| get_proc_address(name));
            let before = Before::new(&gl);
            let program = program(&gl)?;
            let corners = gl.create_buffer().map_err(anyhow::Error::msg)?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
            let all: Vec<u8> = [-1f32, -1., 1., -1., -1., 1., 1., 1.]
                .iter()
                .flat_map(|v| v.to_ne_bytes())
                .collect();
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &all, glow::STATIC_DRAW);
            let planes = [texture(&gl)?, texture(&gl)?, texture(&gl)?];
            let target = gl.create_framebuffer().map_err(anyhow::Error::msg)?;
            let has_sixteen = gl.supported_extensions().contains("GL_EXT_texture_norm16");
            before.again(&gl);
            Ok(Self {
                has_sixteen,
                gl,
                program,
                corners,
                planes,
                room: None,
                target,
                shown: None,
            })
        }
    }

    /// Draws it in this size. Only while Slint is about to draw.
    pub fn draw(
        &mut self,
        facts: &Facts,
        frame: &Frame,
        size: (u32, u32),
    ) -> anyhow::Result<Image> {
        let size = (size.0.clamp(1, 8192), size.1.clamp(1, 8192));
        // SAFETY: the context is current, as `Canvas` says, and the picture's bytes stay where they
        // are until `frame` goes, after this. They are only copied.
        unsafe {
            let before = Before::new(&self.gl);
            let done = self.paint(facts, frame, size);
            before.again(&self.gl);
            let texture = done?;
            let image = BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(texture, size.into());
            Ok(image.build())
        }
    }

    unsafe fn paint(
        &mut self,
        facts: &Facts,
        frame: &Frame,
        size: (u32, u32),
    ) -> anyhow::Result<NonZeroU32> {
        let gl = &self.gl;
        // SAFETY: see `draw`.
        unsafe {
            for what in [
                glow::BLEND,
                glow::SCISSOR_TEST,
                glow::CULL_FACE,
                glow::STENCIL_TEST,
            ] {
                gl.disable(what);
            }
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            let half = facts.half();
            let kind = self.kind(facts);
            let (keeps, format, steps) = kind.names();
            let now = (facts.width, facts.height, kind);
            let mut from = frame.bytes(facts);
            for (i, bytes) in facts.planes().into_iter().enumerate() {
                let (wide, high) = if i == 0 {
                    (facts.width, facts.height)
                } else {
                    half
                };
                let (wide, high) = (wide as i32, high as i32);
                let pixels = PixelUnpackData::Slice(Some(std::slice::from_raw_parts(from, bytes)));
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.planes[i]));
                let all = glow::TEXTURE_2D;
                if self.room == Some(now) {
                    gl.tex_sub_image_2d(all, 0, 0, 0, wide, high, format, steps, pixels);
                } else {
                    let near = if kind == Kind::Two {
                        glow::NEAREST
                    } else {
                        glow::LINEAR
                    };
                    for what in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                        gl.tex_parameter_i32(all, what, near as i32);
                    }
                    let keeps = keeps as i32;
                    gl.tex_image_2d(all, 0, keeps, wide, high, 0, format, steps, pixels);
                }
                from = from.add(bytes);
            }
            self.room = Some(now);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.target));
            // The texture units keep the planes.
            gl.active_texture(glow::TEXTURE3);
            let kept = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            if self.shown.is_none_or(|(_, was)| was != size) {
                if let Some((old, _)) = self.shown.take() {
                    gl.delete_texture(old);
                }
                let texture = texture(gl)?;
                let (rgba, byte) = (glow::RGBA, glow::UNSIGNED_BYTE);
                let (wide, high) = (size.0 as i32, size.1 as i32);
                let none = PixelUnpackData::Slice(None);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    rgba as i32,
                    wide,
                    high,
                    0,
                    rgba,
                    byte,
                    none,
                );
                let (to, all) = (glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D);
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, to, all, Some(texture), 0);
                self.shown = Some((texture, size));
                let state = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                ensure!(
                    state == glow::FRAMEBUFFER_COMPLETE,
                    "can't draw into a picture"
                );
            }
            gl.bind_texture(glow::TEXTURE_2D, kept);
            gl.viewport(0, 0, size.0 as i32, size.1 as i32);
            gl.use_program(Some(self.program));
            self.tell(facts, frame.look, size);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.corners));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.disable_vertex_attrib_array(0);
            let (texture, _) = self.shown.context("there is no picture")?;
            Ok(texture.0)
        }
    }

    fn kind(&self, facts: &Facts) -> Kind {
        match (facts.deep, self.has_sixteen) {
            (false, _) => Kind::Eight,
            (true, true) => Kind::Sixteen,
            (true, false) => Kind::Two,
        }
    }

    unsafe fn tell(&self, facts: &Facts, look: Look, size: (u32, u32)) {
        let gl = &self.gl;
        // SAFETY: see `draw`.
        unsafe {
            let at = |name: &str| gl.get_uniform_location(self.program, name);
            gl.uniform_1_i32_slice(at("planes[0]").as_ref(), &[0, 1, 2]);
            let [x, y] = turned(facts.turn);
            let by_column = [x[0], y[0], 0., x[1], y[1], 0., x[2], y[2], 1.];
            gl.uniform_matrix_3_f32_slice(at("turn").as_ref(), false, &by_column);
            // A quarter of a pixel on the screen, but not more than what is next to each other.
            let (wide, high) = match facts.turn % 2 {
                0 => size,
                _ => (size.1, size.0),
            };
            let kind = self.kind(facts);
            let by = |many: u32, pixels: u32| {
                let much = many as f32 / pixels as f32;
                if much > 1. || kind == Kind::Two {
                    0.25 / pixels as f32
                } else {
                    0.
                }
            };
            let (x, y) = (by(facts.width, wide), by(facts.height, high));
            gl.uniform_2_f32(at("apart").as_ref(), x, y);
            for (name, [y, u, v, more]) in ["mix_r", "mix_g", "mix_b"]
                .into_iter()
                .zip(look.mix(facts.deep))
            {
                gl.uniform_4_f32(at(name).as_ref(), y, u, v, more);
            }
            let (low, high) = kind.number();
            gl.uniform_2_f32(at("number").as_ref(), low, high);
            let light = match look.light {
                Light::Usual => 0,
                Light::Pq => 1,
                Light::Hlg => 2,
            };
            gl.uniform_1_i32(at("light").as_ref(), light);
            gl.uniform_1_i32(at("wide").as_ref(), look.wide.into());
            let (paper, most, knee) = Look::numbers();
            gl.uniform_3_f32(at("paper").as_ref(), paper, most, knee);
        }
    }
}

unsafe fn texture(gl: &glow::Context) -> anyhow::Result<glow::Texture> {
    // SAFETY: the context is current.
    unsafe {
        let texture = gl.create_texture().map_err(anyhow::Error::msg)?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        for (what, how) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, what, how as i32);
        }
        Ok(texture)
    }
}

unsafe fn program(gl: &glow::Context) -> anyhow::Result<glow::Program> {
    // SAFETY: the context is current.
    unsafe {
        let program = gl.create_program().map_err(anyhow::Error::msg)?;
        for (kind, text) in [
            (glow::VERTEX_SHADER, CORNERS),
            (glow::FRAGMENT_SHADER, COLORS),
        ] {
            let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
            gl.shader_source(shader, text);
            gl.compile_shader(shader);
            let fine = gl.get_shader_compile_status(shader);
            ensure!(fine, "a shader: {}", gl.get_shader_info_log(shader));
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.bind_attrib_location(program, 0, "corner");
        gl.link_program(program);
        let fine = gl.get_program_link_status(program);
        ensure!(fine, "the shaders: {}", gl.get_program_info_log(program));
        Ok(program)
    }
}

/// The color at a point of the shown picture, both from 0 to 1.
fn color(
    facts: &Facts,
    bytes: *const u8,
    look: Look,
    mix: &[[f32; 4]; 3],
    at: (f32, f32),
) -> Rgba8Pixel {
    let [x, y] = turned(facts.turn).map(|row| row[0] * at.0 + row[1] * at.1 + row[2]);
    let (each, most) = if facts.deep { (2, 1023.) } else { (1, 255.) };
    let (mut before, mut from) = (0, [0f32; 3]);
    for (i, size) in facts.planes().into_iter().enumerate() {
        let (wide, high) = if i == 0 {
            (facts.width, facts.height)
        } else {
            facts.half()
        };
        let place = |at: f32, all: u32| ((at * all as f32).max(0.) as usize).min(all as usize - 1);
        let here = before + (place(y, high) * wide as usize + place(x, wide)) * each;
        // SAFETY: inside of this plane, and the picture isn't given back while this is used.
        from[i] = unsafe {
            match facts.deep {
                true => f32::from(bytes.add(here).cast::<u16>().read_unaligned()) / most,
                false => f32::from(bytes.add(here).read()) / most,
            }
        };
        before += size;
    }
    let color = mix.map(|row| row[0] * from[0] + row[1] * from[1] + row[2] * from[2] + row[3]);
    let [r, g, b] = look.onto_screen(color).map(|v| (v * 255.).round() as u8);
    Rgba8Pixel::new(r, g, b, 255)
}

/// The same without a graphics chip, or for the glass, which needs only a few pixels: this part of
/// the shown picture, from 0 to 1, in this size.
pub fn by_hand(facts: &Facts, frame: &Frame, part: [f32; 4], size: (u32, u32)) -> Pixels {
    let mut pixels = Pixels::new(size.0.max(1), size.1.max(1));
    let (wide, high) = (pixels.width(), pixels.height());
    let (mix, bytes) = (frame.look.mix(facts.deep), frame.bytes(facts));
    let [left, top, width, height] = part;
    for (i, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % wide, i as u32 / wide);
        let at = (
            left + (x as f32 + 0.5) / wide as f32 * width,
            top + (y as f32 + 0.5) / high as f32 * height,
        );
        // Beside the picture there is nothing.
        if (0. ..1.).contains(&at.0) && (0. ..1.).contains(&at.1) {
            *pixel = color(facts, bytes, frame.look, &mix, at);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_turns_to_the_right() {
        // The top left corner of what is shown, after a quarter to the right, was the bottom left.
        let of =
            |turn: u8, x: f32, y: f32| turned(turn).map(|row| row[0] * x + row[1] * y + row[2]);
        assert_eq!(of(0, 0.2, 0.3), [0.2, 0.3]);
        assert_eq!(of(1, 0., 0.), [0., 1.]);
        assert_eq!(of(2, 0., 0.), [1., 1.]);
        assert_eq!(of(3, 0., 0.), [1., 0.]);
    }

    #[test]
    fn two_bytes_are_one_number() {
        let (low, high) = Kind::Two.number();
        let of = |v: u16| {
            let [a, b] = v.to_le_bytes().map(|v| f32::from(v) / 255.);
            a * low + b * high
        };
        assert!((of(1023) - 1.).abs() < 1e-4 && (of(256) - 256. / 1023.).abs() < 1e-4);
    }
}
