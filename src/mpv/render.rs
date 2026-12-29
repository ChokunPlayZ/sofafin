//! Draws mpv's video with the window's OpenGL context: underneath the interface, or into a
//! texture that the interface places itself.

use super::api::{Core, RawRender, RenderParam};
use glow::HasContext;
use std::cell::Cell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::num::NonZeroU32;
use std::ptr;
use std::rc::Rc;

const PARAM_INVALID: c_int = 0;
const PARAM_API_TYPE: c_int = 1;
const PARAM_OPENGL_INIT: c_int = 2;
const PARAM_OPENGL_FBO: c_int = 3;
const PARAM_FLIP_Y: c_int = 4;
const PARAM_X11_DISPLAY: c_int = 8;
const PARAM_WAYLAND_DISPLAY: c_int = 9;
const PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;

type LoadFn = dyn Fn(&CStr) -> *const c_void;
type Loader<'a> = &'a (dyn Fn(&CStr) -> *const c_void + 'a);

thread_local! {
    /// The OpenGL loader of the call in progress; mpv may look up functions during any of them.
    static LOADER: Cell<Option<&'static LoadFn>> = const { Cell::new(None) };
}

fn with_loader<R>(loader: Loader, run: impl FnOnce() -> R) -> R {
    // SAFETY: only the lifetime changes, and the pointer is cleared before the borrow ends.
    let loader = unsafe { std::mem::transmute::<Loader, &'static LoadFn>(loader) };
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            LOADER.set(None);
        }
    }
    LOADER.set(Some(loader));
    let _clear = Clear;
    run()
}

unsafe extern "C" fn get_proc_address(_: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `LOADER` is only set while its referent is borrowed; mpv passes a valid name.
    LOADER.get().map_or(ptr::null_mut(), |loader| unsafe { loader(CStr::from_ptr(name)).cast_mut() })
}

#[repr(C)]
struct OpenGlInit {
    get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    context: *mut c_void,
    /// Read only by libmpv 1.x.
    extra_extensions: *const c_char,
}

#[repr(C)]
struct OpenGlFbo {
    fbo: c_int,
    width: c_int,
    height: c_int,
    internal_format: c_int,
}

/// The window system connection, which hardware decoding needs to share surfaces.
#[derive(Clone, Copy)]
pub enum Display {
    X11(*mut c_void),
    Wayland(*mut c_void),
    Other,
}

type Update = Box<dyn Fn() + Send + Sync>;

/// A texture of the video, and the framebuffer that draws into it.
struct Target {
    texture: glow::NativeTexture,
    framebuffer: glow::NativeFramebuffer,
    size: (u32, u32),
}

pub struct Renderer {
    core: Rc<Core>,
    context: *mut RawRender,
    gl: glow::Context,
    target: Option<Target>,
    /// Owned. A raw pointer because mpv's threads read it until the context is freed.
    update: *mut Update,
}

impl Renderer {
    /// Requires the window's OpenGL context to be current. `update` is called from any
    /// thread when a new frame is available, and must not call mpv.
    pub fn new(core: Rc<Core>, loader: Loader, display: Display, update: Update) -> Option<Renderer> {
        // SAFETY: the loader belongs to the current context.
        let gl = unsafe { glow::Context::from_loader_function_cstr(|name| loader(name)) };
        let mut init = OpenGlInit { get_proc_address, context: ptr::null_mut(), extra_extensions: ptr::null() };
        let mut params = vec![
            RenderParam { kind: PARAM_API_TYPE, data: c"opengl".as_ptr().cast_mut().cast() },
            RenderParam { kind: PARAM_OPENGL_INIT, data: (&raw mut init).cast() },
        ];
        match display {
            Display::X11(display) if !display.is_null() => {
                params.push(RenderParam { kind: PARAM_X11_DISPLAY, data: display })
            }
            Display::Wayland(display) if !display.is_null() => {
                params.push(RenderParam { kind: PARAM_WAYLAND_DISPLAY, data: display })
            }
            _ => {}
        }
        params.push(RenderParam { kind: PARAM_INVALID, data: ptr::null_mut() });
        // SAFETY: plain state changes on the current context.
        unsafe { reset_state(&gl) };
        let mut context = ptr::null_mut();
        // SAFETY: the parameters are valid and terminated, and the GL context is current.
        let result = with_loader(loader, || unsafe {
            (core.lib.mpv_render_context_create)(&mut context, core.handle, params.as_mut_ptr())
        });
        if result < 0 {
            return None;
        }
        let update = Box::into_raw(Box::new(update));
        unsafe extern "C" fn notify(update: *mut c_void) {
            // SAFETY: points to the closure, which outlives the render context.
            unsafe { (*update.cast::<Update>())() }
        }
        // SAFETY: the context was just created; `drop` frees the closure after the context.
        unsafe {
            (core.lib.mpv_render_context_set_update_callback)(context, Some(notify), update.cast());
        }
        Some(Renderer { core, context, gl, target: None, update })
    }

    /// Draws the current frame into the bound framebuffer. The GL context must be current.
    pub fn render(&self, loader: Loader, width: u32, height: u32) {
        // SAFETY: a plain state query on the current context.
        let bound = unsafe { self.gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) };
        // OpenGL's window origin is at the bottom left.
        self.draw(loader, bound, (width, height), true);
    }

    /// Draws the current frame into a texture, whose first row is the top of the picture.
    /// Returns its name, and whether it replaced the texture returned before.
    pub fn render_to_texture(&mut self, loader: Loader, width: u32, height: u32) -> Option<(NonZeroU32, bool)> {
        let size = (width.max(1), height.max(1));
        let new = self.target.as_ref().is_none_or(|target| target.size != size);
        if new {
            self.release_texture();
            // SAFETY: the context is current, as for every method here.
            self.target = unsafe { create_target(&self.gl, size) };
        }
        let target = self.target.as_ref()?;
        let (texture, framebuffer) = (target.texture.0, target.framebuffer.0.get() as c_int);
        self.draw(loader, framebuffer, size, false);
        Some((texture, new))
    }

    /// Frees the texture. Nothing may show it any more. The GL context must be current.
    pub fn release_texture(&mut self) {
        if let Some(target) = self.target.take() {
            // SAFETY: both were created by this context.
            unsafe {
                self.gl.delete_framebuffer(target.framebuffer);
                self.gl.delete_texture(target.texture);
            }
        }
    }

    /// Leaves the framebuffer that was bound before bound again.
    fn draw(&self, loader: Loader, fbo: c_int, (width, height): (u32, u32), flip: bool) {
        // SAFETY: plain state queries and changes on the current context.
        let bound = unsafe {
            reset_state(&self.gl);
            self.gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING)
        };
        let mut target = OpenGlFbo { fbo, width: width as c_int, height: height as c_int, internal_format: 0 };
        let (mut flip, mut block) = (c_int::from(flip), 0 as c_int);
        let mut params = [
            RenderParam { kind: PARAM_OPENGL_FBO, data: (&raw mut target).cast() },
            RenderParam { kind: PARAM_FLIP_Y, data: (&raw mut flip).cast() },
            RenderParam { kind: PARAM_BLOCK_FOR_TARGET_TIME, data: (&raw mut block).cast() },
            RenderParam { kind: PARAM_INVALID, data: ptr::null_mut() },
        ];
        // SAFETY: valid context and terminated parameters.
        with_loader(loader, || unsafe {
            (self.core.lib.mpv_render_context_update)(self.context);
            (self.core.lib.mpv_render_context_render)(self.context, params.as_mut_ptr());
        });
        // SAFETY: restores the binding queried above.
        unsafe {
            let bound = NonZeroU32::new(bound as u32).map(glow::NativeFramebuffer);
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, bound);
            reset_state(&self.gl);
        }
    }
}

impl Drop for Renderer {
    /// The GL context must be current.
    fn drop(&mut self) {
        self.release_texture();
        // SAFETY: the callback is removed before the closure it points to is freed.
        unsafe {
            (self.core.lib.mpv_render_context_set_update_callback)(self.context, None, ptr::null_mut());
            (self.core.lib.mpv_render_context_free)(self.context);
            drop(Box::from_raw(self.update));
        }
    }
}

/// Leaves the framebuffer and texture bindings as they were, apart from texture unit 0.
unsafe fn create_target(gl: &glow::Context, size: (u32, u32)) -> Option<Target> {
    // SAFETY: core functions, and only names that were just created.
    unsafe {
        let bound = NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32);
        reset_state(gl);
        let texture = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        let (width, height) = (size.0 as i32, size.1 as i32);
        let (format, pixels) = (glow::RGBA, glow::PixelUnpackData::Slice(None));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, width, height, 0, format, glow::UNSIGNED_BYTE, pixels);
        for (parameter, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
        }
        gl.bind_texture(glow::TEXTURE_2D, None);
        let Ok(framebuffer) = gl.create_framebuffer() else {
            gl.delete_texture(texture);
            return None;
        };
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
        let complete = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        gl.bind_framebuffer(glow::FRAMEBUFFER, bound.map(glow::NativeFramebuffer));
        if !complete {
            gl.delete_framebuffer(framebuffer);
            gl.delete_texture(texture);
            return None;
        }
        Some(Target { texture, framebuffer, size })
    }
}

/// mpv and the interface renderer both expect OpenGL's default state on entry.
unsafe fn reset_state(gl: &glow::Context) {
    // SAFETY: core functions available in every supported context version.
    unsafe {
        for capability in [glow::BLEND, glow::CULL_FACE, glow::DEPTH_TEST, glow::SCISSOR_TEST, glow::STENCIL_TEST] {
            gl.disable(capability);
        }
        gl.color_mask(true, true, true, true);
        gl.use_program(None);
        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
        gl.pixel_store_i32(glow::UNPACK_SKIP_ROWS, 0);
        gl.pixel_store_i32(glow::UNPACK_SKIP_PIXELS, 0);
    }
}
