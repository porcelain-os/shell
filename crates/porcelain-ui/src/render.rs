//! GPU compositing with EGL and OpenGL ES 2.
//!
//! The bar's pieces are textures; a frame clears to the glass tint and draws them as quads.
//! Frames tell the compositor which rectangles changed (EGL_KHR_swap_buffers_with_damage).

use std::ffi::c_void;
use std::ptr;

use anyhow::{Context as _, anyhow, bail};
use cairo::ImageSurface;
use glow::HasContext;
use khronos_egl as egl;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};
use wayland_egl::WlEglSurface;

use crate::liquid::{Liquid, MAX_PILLS};

const EGL_PLATFORM_WAYLAND_KHR: egl::Enum = 0x31D8;

type SwapWithDamage = unsafe extern "system" fn(
    egl::EGLDisplay,
    egl::EGLSurface,
    *const egl::Int,
    egl::Int,
) -> egl::Boolean;

const VERTEX: &str = r#"
attribute vec2 a_pos;
uniform vec4 u_rect;
uniform vec2 u_viewport;
varying vec2 v_uv;
void main() {
    vec2 p = u_rect.xy + a_pos * u_rect.zw;
    v_uv = a_pos;
    gl_Position = vec4(p.x / u_viewport.x * 2.0 - 1.0, 1.0 - p.y / u_viewport.y * 2.0, 0.0, 1.0);
}
"#;

// Cairo's ARGB32 is BGRA in memory, premultiplied, which is what the compositor expects.
const FRAGMENT: &str = r#"
precision mediump float;
varying vec2 v_uv;
uniform sampler2D u_tex;
uniform float u_alpha;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv).bgra * u_alpha;
}
"#;

// Liquid dots (see `liquid.rs`, which does the same on the CPU): capsules joined with a smooth
// minimum; each pixel's opacity comes from the capsules nearest to it. Premultiplied output.
const LIQUID_FRAGMENT: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
uniform vec4 u_pills[16];
uniform vec2 u_style[16];
uniform int u_count;
uniform float u_center_y;
uniform float u_reach;
uniform float u_scale;
uniform float u_height;
uniform vec4 u_color;
void main() {
    vec2 p = vec2(gl_FragCoord.x, u_height - gl_FragCoord.y);
    float field = 1e6;
    float weights = 0.0;
    float weighted = 0.0;
    for (int i = 0; i < 16; i++) {
        if (i >= u_count) break;
        vec4 c = u_pills[i];
        float cx = clamp(p.x, c.x, c.y);
        float d = length(vec2(p.x - cx, p.y - u_center_y)) - c.z;
        if (i == 0) {
            field = d;
        } else {
            float h = clamp(0.5 + 0.5 * (d - field) / u_reach, 0.0, 1.0);
            field = d + (field - d) * h - u_reach * h * (1.0 - h);
        }
        float w = u_style[i].y * exp(-1.6 * max(d / u_scale, -3.0));
        weights += w;
        weighted += w * u_style[i].x;
    }
    float coverage = clamp(0.5 - field, 0.0, 1.0);
    float a = weights > 0.0 ? coverage * weighted / weights * u_color.a : 0.0;
    gl_FragColor = vec4(u_color.rgb * a, a);
}
"#;

/// A rectangle in physical pixels, top-left origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub struct Texture {
    raw: glow::Texture,
    pub width: i32,
    pub height: i32,
}

/// One texture drawn at a position, with an opacity.
pub struct Draw<'a> {
    pub texture: &'a Texture,
    pub x: i32,
    pub y: i32,
    pub alpha: f32,
}

pub struct Gpu {
    egl: egl::Instance<egl::Static>,
    display: egl::Display,
    config: egl::Config,
    context: egl::Context,
    gl: glow::Context,
    program: glow::Program,
    quad: glow::Buffer,
    u_rect: glow::UniformLocation,
    u_viewport: glow::UniformLocation,
    u_alpha: glow::UniformLocation,
    liquid: LiquidProgram,
    swap_with_damage: Option<SwapWithDamage>,
}

struct LiquidProgram {
    program: glow::Program,
    u_rect: glow::UniformLocation,
    u_viewport: glow::UniformLocation,
    u_pills: glow::UniformLocation,
    u_style: glow::UniformLocation,
    u_count: glow::UniformLocation,
    u_center_y: glow::UniformLocation,
    u_reach: glow::UniformLocation,
    u_scale: glow::UniformLocation,
    u_height: glow::UniformLocation,
    u_color: glow::UniformLocation,
}

/// An EGL window surface for one wl_surface.
pub struct Target {
    window: WlEglSurface,
    surface: egl::Surface,
    pub width: i32,
    pub height: i32,
}

impl Gpu {
    pub fn new(conn: &Connection) -> anyhow::Result<Self> {
        let egl = egl::Instance::new(egl::Static);
        let native = conn.backend().display_ptr() as *mut c_void;
        let display = unsafe {
            egl.get_platform_display(EGL_PLATFORM_WAYLAND_KHR, native, &[egl::ATTRIB_NONE])
        }
        .context("no EGL display")?;
        egl.initialize(display).context("can't initialize EGL")?;
        egl.bind_api(egl::OPENGL_ES_API)?;

        let attributes = [
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES2_BIT,
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::ALPHA_SIZE,
            8,
            egl::NONE,
        ];
        let config = egl
            .choose_first_config(display, &attributes)?
            .context("no EGL config with alpha")?;
        let context = egl
            .create_context(
                display,
                config,
                None,
                &[egl::CONTEXT_CLIENT_VERSION, 2, egl::NONE],
            )
            .context("can't create a GLES 2 context")?;
        // Surfaceless (EGL_KHR_surfaceless_context, everywhere in Mesa) to set up GL.
        egl.make_current(display, None, None, Some(context))
            .context("can't make the context current")?;

        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                egl.get_proc_address(name)
                    .map_or(ptr::null(), |f| f as *const c_void)
            })
        };

        let extensions = egl
            .query_string(Some(display), egl::EXTENSIONS)?
            .to_string_lossy()
            .into_owned();
        let swap_with_damage = ["eglSwapBuffersWithDamageKHR", "eglSwapBuffersWithDamageEXT"]
            .into_iter()
            .zip([
                "EGL_KHR_swap_buffers_with_damage",
                "EGL_EXT_swap_buffers_with_damage",
            ])
            .find(|(_, ext)| extensions.split(' ').any(|e| e == *ext))
            .and_then(|(name, _)| egl.get_proc_address(name))
            .map(|f| unsafe { std::mem::transmute::<extern "system" fn(), SwapWithDamage>(f) });

        unsafe {
            let program = link_program(&gl, FRAGMENT)?;
            let liquid_program = link_program(&gl, LIQUID_FRAGMENT)?;
            let quad = gl.create_buffer().map_err(|e| anyhow!(e))?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(quad));
            let vertices: [f32; 8] = [0., 0., 1., 0., 0., 1., 1., 1.];
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes_of(&vertices), glow::STATIC_DRAW);
            let uniform = |name| {
                gl.get_uniform_location(program, name)
                    .with_context(|| format!("no {name}"))
            };
            let lu = |name| {
                gl.get_uniform_location(liquid_program, name)
                    .with_context(|| format!("no {name}"))
            };
            let liquid = LiquidProgram {
                program: liquid_program,
                u_rect: lu("u_rect")?,
                u_viewport: lu("u_viewport")?,
                u_pills: lu("u_pills")?,
                u_style: lu("u_style")?,
                u_count: lu("u_count")?,
                u_center_y: lu("u_center_y")?,
                u_reach: lu("u_reach")?,
                u_scale: lu("u_scale")?,
                u_height: lu("u_height")?,
                u_color: lu("u_color")?,
            };
            Ok(Self {
                liquid,
                u_rect: uniform("u_rect")?,
                u_viewport: uniform("u_viewport")?,
                u_alpha: uniform("u_alpha")?,
                egl,
                display,
                config,
                context,
                gl,
                program,
                quad,
                swap_with_damage,
            })
        }
    }

    pub fn create_target(
        &self,
        surface: &WlSurface,
        width: i32,
        height: i32,
    ) -> anyhow::Result<Target> {
        let window = WlEglSurface::new(surface.id(), width, height)
            .context("can't create a wl_egl_window")?;
        let egl_surface = unsafe {
            self.egl.create_platform_window_surface(
                self.display,
                self.config,
                window.ptr() as egl::NativeWindowType,
                &[egl::ATTRIB_NONE],
            )
        }
        .context("can't create an EGL surface")?;
        self.egl.make_current(
            self.display,
            Some(egl_surface),
            Some(egl_surface),
            Some(self.context),
        )?;
        // Frames are paced by the compositor's frame callbacks; never block in eglSwapBuffers.
        self.egl.swap_interval(self.display, 0)?;
        Ok(Target {
            window,
            surface: egl_surface,
            width,
            height,
        })
    }

    pub fn destroy_target(&self, target: Target) {
        let _ = self
            .egl
            .make_current(self.display, None, None, Some(self.context));
        let _ = self.egl.destroy_surface(self.display, target.surface);
        drop(target.window);
    }

    pub fn resize(&self, target: &mut Target, width: i32, height: i32) {
        if (target.width, target.height) != (width, height) {
            target.window.resize(width, height, 0, 0);
            target.width = width;
            target.height = height;
        }
    }

    /// Makes `target` current, so textures can be created and frames drawn.
    pub fn bind(&self, target: &Target) -> anyhow::Result<()> {
        self.egl.make_current(
            self.display,
            Some(target.surface),
            Some(target.surface),
            Some(self.context),
        )?;
        Ok(())
    }

    pub fn upload(&self, mut image: ImageSurface) -> anyhow::Result<Texture> {
        image.flush();
        let (width, height) = (image.width(), image.height());
        if image.stride() != width * 4 {
            bail!("unexpected image stride");
        }
        let data = image.data()?;
        unsafe {
            let gl = &self.gl;
            let raw = gl.create_texture().map_err(|e| anyhow!(e))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(raw));
            for (param, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
            }
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width,
                height,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&data)),
            );
            Ok(Texture { raw, width, height })
        }
    }

    pub fn delete(&self, texture: Texture) {
        unsafe { self.gl.delete_texture(texture.raw) };
    }

    /// Draws a frame and presents it. `background` is premultiplied. `damage` lists what
    /// changed since the last frame (top-left origin); empty means everything.
    ///
    /// Requests that must apply with this frame (a frame callback, the viewport) must be made
    /// on the wl_surface before this call: presenting commits the surface.
    pub fn present(
        &self,
        target: &Target,
        background: [f32; 4],
        draws: &[Draw],
        liquid: Option<&Liquid>,
        damage: &[Rect],
    ) -> anyhow::Result<()> {
        self.bind(target)?;
        let gl = &self.gl;
        unsafe {
            gl.viewport(0, 0, target.width, target.height);
            gl.clear_color(background[0], background[1], background[2], background[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);

            gl.use_program(Some(self.program));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.quad));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_2_f32(
                Some(&self.u_viewport),
                target.width as f32,
                target.height as f32,
            );

            for draw in draws {
                gl.bind_texture(glow::TEXTURE_2D, Some(draw.texture.raw));
                gl.uniform_4_f32(
                    Some(&self.u_rect),
                    draw.x as f32,
                    draw.y as f32,
                    draw.texture.width as f32,
                    draw.texture.height as f32,
                );
                gl.uniform_1_f32(Some(&self.u_alpha), draw.alpha);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }

            // Liquid dots go over their hover glows.
            if let Some(liquid) = liquid.filter(|l| !l.pills.is_empty()) {
                let p = &self.liquid;
                gl.use_program(Some(p.program));
                let r = liquid.rect;
                gl.uniform_4_f32(
                    Some(&p.u_rect),
                    r.x as f32,
                    r.y as f32,
                    r.w as f32,
                    r.h as f32,
                );
                gl.uniform_2_f32(
                    Some(&p.u_viewport),
                    target.width as f32,
                    target.height as f32,
                );
                let pills = &liquid.pills[..liquid.pills.len().min(MAX_PILLS)];
                let mut ends = Vec::with_capacity(pills.len() * 4);
                let mut style = Vec::with_capacity(pills.len() * 2);
                for pill in pills {
                    let left = pill.x + pill.radius;
                    let right = (pill.x + pill.width - pill.radius).max(left);
                    ends.extend([left, right, pill.radius, 0.]);
                    style.extend([pill.alpha, pill.weight]);
                }
                gl.uniform_4_f32_slice(Some(&p.u_pills), &ends);
                gl.uniform_2_f32_slice(Some(&p.u_style), &style);
                gl.uniform_1_i32(Some(&p.u_count), pills.len() as i32);
                gl.uniform_1_f32(Some(&p.u_center_y), liquid.center_y);
                gl.uniform_1_f32(Some(&p.u_reach), liquid.reach);
                gl.uniform_1_f32(Some(&p.u_scale), liquid.scale);
                gl.uniform_1_f32(Some(&p.u_height), target.height as f32);
                let c = liquid.color;
                gl.uniform_4_f32(Some(&p.u_color), c.r, c.g, c.b, c.a);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }

        match (self.swap_with_damage, damage.is_empty()) {
            (Some(swap), false) => {
                // EGL damage rectangles have a bottom-left origin.
                let rects: Vec<egl::Int> = damage
                    .iter()
                    .flat_map(|r| [r.x, target.height - r.y - r.h, r.w, r.h])
                    .collect();
                let ok = unsafe {
                    swap(
                        self.display.as_ptr(),
                        target.surface.as_ptr(),
                        rects.as_ptr(),
                        damage.len() as egl::Int,
                    )
                };
                if ok != egl::TRUE {
                    bail!("eglSwapBuffersWithDamage failed");
                }
            }
            _ => self.egl.swap_buffers(self.display, target.surface)?,
        }
        Ok(())
    }
}

unsafe fn link_program(gl: &glow::Context, fragment: &str) -> anyhow::Result<glow::Program> {
    unsafe {
        let program = gl.create_program().map_err(|e| anyhow!(e))?;
        let mut shaders = Vec::new();
        for (kind, source) in [
            (glow::VERTEX_SHADER, VERTEX),
            (glow::FRAGMENT_SHADER, fragment),
        ] {
            let shader = gl.create_shader(kind).map_err(|e| anyhow!(e))?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                bail!("shader: {}", gl.get_shader_info_log(shader));
            }
            gl.attach_shader(program, shader);
            shaders.push(shader);
        }
        gl.bind_attrib_location(program, 0, "a_pos");
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            bail!("program: {}", gl.get_program_info_log(program));
        }
        for shader in shaders {
            gl.detach_shader(program, shader);
            gl.delete_shader(shader);
        }
        Ok(program)
    }
}

fn bytes_of(v: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}
