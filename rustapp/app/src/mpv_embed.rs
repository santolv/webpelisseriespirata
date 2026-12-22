//! Reproductor mpv incrustado de verdad dentro de egui: libmpv (libmpv-2.dll)
//! con la API de render OpenGL. El vídeo se dibuja en una textura/FBO que
//! egui compone en su propia ventana; así los controles egui van ENCIMA del
//! vídeo (sin ventanas externas ni mpv.exe con --wid).
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;
use eframe::glow;
use eframe::glow::HasContext as _;

type MpvHandle = c_void;
type MpvRenderContext = c_void;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;
const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_LOG_MESSAGE: c_int = 2;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;

#[repr(C)]
struct MpvRenderParam {
    kind: c_int,
    data: *mut c_void,
}
#[repr(C)]
struct MpvOpenglInitParams {
    get_proc_address: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}
#[repr(C)]
struct MpvOpenglFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}
#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}
#[repr(C)]
struct MpvEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}
#[repr(C)]
struct MpvEventLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}
#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

type FnRenderUpdate = Option<unsafe extern "C" fn(*mut c_void)>;

/// Tabla de funciones de libmpv cargada dinámicamente (libmpv-2.dll).
struct LibMpv {
    _lib: libloading::Library,
    mpv_create: unsafe extern "C" fn() -> *mut MpvHandle,
    mpv_initialize: unsafe extern "C" fn(*mut MpvHandle) -> c_int,
    mpv_terminate_destroy: unsafe extern "C" fn(*mut MpvHandle),
    mpv_set_option_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    mpv_set_property_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    mpv_command: unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int,
    mpv_observe_property:
        unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int) -> c_int,
    mpv_wait_event: unsafe extern "C" fn(*mut MpvHandle, f64) -> *mut MpvEvent,
    mpv_set_wakeup_callback:
        unsafe extern "C" fn(*mut MpvHandle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void),
    mpv_error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    mpv_request_log_messages: unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> c_int,
    mpv_render_context_create: unsafe extern "C" fn(
        *mut *mut MpvRenderContext,
        *mut MpvHandle,
        *mut MpvRenderParam,
    ) -> c_int,
    mpv_render_context_set_update_callback:
        unsafe extern "C" fn(*mut MpvRenderContext, FnRenderUpdate, *mut c_void),
    mpv_render_context_update: unsafe extern "C" fn(*mut MpvRenderContext) -> u64,
    mpv_render_context_render:
        unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int,
    mpv_render_context_report_swap: unsafe extern "C" fn(*mut MpvRenderContext),
    mpv_render_context_free: unsafe extern "C" fn(*mut MpvRenderContext),
}

fn sym<T: Copy>(lib: &libloading::Library, name: &str) -> Result<T, String> {
    unsafe {
        let s = lib
            .get::<T>(name.as_bytes())
            .map_err(|e| format!("libmpv: falta {} ({})", name, e))?;
        Ok(*s)
    }
}

fn libmpv_candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            v.push(dir.join("libmpv-2.dll"));
            v.push(dir.join("tools").join("mpv-dev").join("libmpv-2.dll"));
            v.push(dir.join("tools").join("mpv").join("libmpv-2.dll"));
            v.push(dir.join("..").join("tools").join("mpv-dev").join("libmpv-2.dll"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        v.push(cwd.join("tools").join("mpv-dev").join("libmpv-2.dll"));
        v.push(cwd.join("beta-overlay").join("tools").join("mpv-dev").join("libmpv-2.dll"));
        v.push(cwd.join("libmpv-2.dll"));
    }
    v.push(PathBuf::from("tools/mpv-dev/libmpv-2.dll"));
    v.push(PathBuf::from("libmpv-2.dll"));
    v
}

impl LibMpv {
    fn load() -> Result<Self, String> {
        let mut last_err = String::new();
        let mut lib = None;
        for p in libmpv_candidates() {
            if p.exists() || p.components().count() == 1 {
                match unsafe { libloading::Library::new(&p) } {
                    Ok(l) => {
                        crate::log_dbg(&format!("libmpv cargado: {}", p.display()));
                        lib = Some(l);
                        break;
                    }
                    Err(e) => last_err = format!("{}: {}", p.display(), e),
                }
            }
        }
        let lib = lib.ok_or_else(|| format!("libmpv-2.dll no encontrado ({})", last_err))?;
        Ok(Self {
            mpv_create: sym(&lib, "mpv_create")?,
            mpv_initialize: sym(&lib, "mpv_initialize")?,
            mpv_terminate_destroy: sym(&lib, "mpv_terminate_destroy")?,
            mpv_set_option_string: sym(&lib, "mpv_set_option_string")?,
            mpv_set_property_string: sym(&lib, "mpv_set_property_string")?,
            mpv_command: sym(&lib, "mpv_command")?,
            mpv_observe_property: sym(&lib, "mpv_observe_property")?,
            mpv_wait_event: sym(&lib, "mpv_wait_event")?,
            mpv_set_wakeup_callback: sym(&lib, "mpv_set_wakeup_callback")?,
            mpv_error_string: sym(&lib, "mpv_error_string")?,
            mpv_request_log_messages: sym(&lib, "mpv_request_log_messages")?,
            mpv_render_context_create: sym(&lib, "mpv_render_context_create")?,
            mpv_render_context_set_update_callback: sym(&lib,
                "mpv_render_context_set_update_callback",
            )?,
            mpv_render_context_update: sym(&lib, "mpv_render_context_update")?,
            mpv_render_context_render: sym(&lib, "mpv_render_context_render")?,
            mpv_render_context_report_swap: sym(&lib, "mpv_render_context_report_swap")?,
            mpv_render_context_free: sym(&lib, "mpv_render_context_free")?,
            _lib: lib,
        })
    }

    fn err_str(&self, code: c_int) -> String {
        unsafe {
            let p = (self.mpv_error_string)(code);
            if p.is_null() {
                format!("error {}", code)
            } else {
                CStr::from_ptr(p).to_string_lossy().to_string()
            }
        }
    }
}

#[cfg(windows)]
unsafe extern "C" fn gl_get_proc(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    #[link(name = "opengl32")]
    extern "system" {
        fn wglGetProcAddress(name: *const c_char) -> *mut c_void;
    }
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }
    let p = wglGetProcAddress(name);
    let bad = p.is_null()
        || p == 1 as *mut c_void
        || p == 2 as *mut c_void
        || p == 3 as *mut c_void
        || p == (-1isize) as *mut c_void;
    if !bad {
        return p;
    }
    let wide: Vec<u16> = "opengl32.dll".encode_utf16().chain(std::iter::once(0)).collect();
    let m = GetModuleHandleW(wide.as_ptr());
    if m.is_null() {
        return null_mut();
    }
    GetProcAddress(m, name as *const u8)
}

#[cfg(not(windows))]
unsafe extern "C" fn gl_get_proc(_ctx: *mut c_void, _name: *const c_char) -> *mut c_void {
    null_mut()
}

unsafe extern "C" fn wakeup_cb(ctx: *mut c_void) {
    if !ctx.is_null() {
        let ectx = &*(ctx as *const egui::Context);
        ectx.request_repaint();
    }
}

/// Estado compartido entre la app y el paint callback de egui. El callback
/// solo usa `render_ctx` si `alive` es true; al parar el reproductor se anula
/// antes de liberar el contexto de libmpv (sin use-after-free).
pub struct RenderShared {
    api: Arc<LibMpv>,
    render_ctx: AtomicPtr<MpvRenderContext>,
    alive: AtomicBool,
    warned_render: AtomicBool,
    fbo: Mutex<Option<FboState>>,
}

struct FboState {
    gl: Arc<glow::Context>,
    tex: glow::Texture,
    fbo: glow::Framebuffer,
    size: (i32, i32),
    prog: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    u_tex: Option<glow::UniformLocation>,
}

const VS_330: &str = "#version 330 core\nin vec2 a_pos; in vec2 a_uv; out vec2 v_uv; void main(){ v_uv = a_uv; gl_Position = vec4(a_pos, 0.0, 1.0); }";
const FS_330: &str = "#version 330 core\nin vec2 v_uv; out vec4 fragColor; uniform sampler2D u_tex; void main(){ fragColor = texture(u_tex, v_uv); }";
const VS_120: &str = "#version 120\nattribute vec2 a_pos; attribute vec2 a_uv; varying vec2 v_uv; void main(){ v_uv = a_uv; gl_Position = vec4(a_pos, 0.0, 1.0); }";
const FS_120: &str = "#version 120\nvarying vec2 v_uv; uniform sampler2D u_tex; void main(){ gl_FragColor = texture2D(u_tex, v_uv); }";
const VS_ES300: &str = "#version 300 es\nprecision mediump float; in vec2 a_pos; in vec2 a_uv; out vec2 v_uv; void main(){ v_uv = a_uv; gl_Position = vec4(a_pos, 0.0, 1.0); }";
const FS_ES300: &str = "#version 300 es\nprecision mediump float; in vec2 v_uv; out vec4 fragColor; uniform sampler2D u_tex; void main(){ fragColor = texture(u_tex, v_uv); }";

fn compile_shader(gl: &glow::Context, kind: u32, src: &str) -> Result<glow::Shader, String> {
    unsafe {
        let sh = gl.create_shader(kind)?;
        gl.shader_source(sh, src);
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            let log = gl.get_shader_info_log(sh);
            gl.delete_shader(sh);
            return Err(format!("shader: {}", log));
        }
        Ok(sh)
    }
}

impl FboState {
    fn new(gl: Arc<glow::Context>) -> Result<Self, String> {
        unsafe {
            let v = gl.version();
            let (vs_src, fs_src) = if v.is_embedded {
                (VS_ES300, FS_ES300)
            } else if v.major > 3 || (v.major == 3 && v.minor >= 3) {
                (VS_330, FS_330)
            } else {
                (VS_120, FS_120)
            };
            crate::log_dbg(&format!(
                "mpv gl: {:?} {}.{} (embedded={})",
                v, v.major, v.minor, v.is_embedded
            ));
            let vs = compile_shader(&gl, glow::VERTEX_SHADER, vs_src)?;
            let fs = compile_shader(&gl, glow::FRAGMENT_SHADER, fs_src)?;
            let prog = gl.create_program()?;
            gl.attach_shader(prog, vs);
            gl.attach_shader(prog, fs);
            gl.link_program(prog);
            let linked = gl.get_program_link_status(prog);
            let log = gl.get_program_info_log(prog);
            gl.detach_shader(prog, vs);
            gl.detach_shader(prog, fs);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            if !linked {
                gl.delete_program(prog);
                return Err(format!("link shader: {}", log));
            }
            let vao = gl.create_vertex_array()?;
            let vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            // Triangulo-strip en pantalla: abajo-izq, abajo-der, arriba-izq, arriba-der.
            // libmpv deja el FBO con el origen arriba (fila 0 = borde superior),
            // asi que invertimos V al muestrear para que el video se vea derecho.
            let verts: [f32; 16] = [
                -1.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0,
            ];
            let bytes = std::slice::from_raw_parts(verts.as_ptr() as *const u8, verts.len() * 4);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            let stride = 4 * std::mem::size_of::<f32>() as i32;
            let a_pos = gl.get_attrib_location(prog, "a_pos").unwrap_or(0);
            let a_uv = gl.get_attrib_location(prog, "a_uv").unwrap_or(1);
            gl.enable_vertex_attrib_array(a_pos);
            gl.vertex_attrib_pointer_f32(a_pos, 2, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(a_uv);
            gl.vertex_attrib_pointer_f32(
                a_uv,
                2,
                glow::FLOAT,
                false,
                stride,
                2 * std::mem::size_of::<f32>() as i32,
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_vertex_array(None);
            let tex = gl.create_texture()?;
            let fbo = gl.create_framebuffer()?;
            let u_tex = gl.get_uniform_location(prog, "u_tex");
            Ok(Self {
                gl,
                tex,
                fbo,
                size: (0, 0),
                prog,
                vao,
                vbo,
                u_tex,
            })
        }
    }

    fn ensure_size(&mut self, w: i32, h: i32) -> Result<(), String> {
        if self.size == (w, h) {
            return Ok(());
        }
        unsafe {
            let gl = &self.gl;
            gl.bind_texture(glow::TEXTURE_2D, Some(self.tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(self.tex),
                0,
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("FBO incompleto: 0x{:x}", status));
            }
            self.size = (w, h);
        }
        Ok(())
    }
}

impl Drop for FboState {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_program(self.prog);
            self.gl.delete_vertex_array(self.vao);
            self.gl.delete_buffer(self.vbo);
            self.gl.delete_texture(self.tex);
            self.gl.delete_framebuffer(self.fbo);
        }
    }
}

/// Paint callback de egui: renderiza el frame actual de libmpv en el FBO y lo
/// pinta como quad texturizado en el rectángulo del callback.
pub fn paint_mpv(shared: &RenderShared, info: egui::PaintCallbackInfo, gl: &Arc<glow::Context>) {
    let vp = info.viewport_in_pixels();
    let w = vp.width_px.max(0);
    let h = vp.height_px.max(0);
    if w < 2 || h < 2 {
        return;
    }
    if !shared.alive.load(Ordering::Acquire) {
        return;
    }
    let rc = shared.render_ctx.load(Ordering::Acquire);
    if rc.is_null() {
        return;
    }
    let mut guard = match shared.fbo.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if guard.is_none() {
        match FboState::new(gl.clone()) {
            Ok(s) => *guard = Some(s),
            Err(e) => {
                if !shared.warned_render.swap(true, Ordering::Relaxed) {
                    crate::log_dbg(&format!("mpv paint: {}", e));
                }
                return;
            }
        }
    }
    let state = guard.as_mut().unwrap();
    if let Err(e) = state.ensure_size(w, h) {
        if !shared.warned_render.swap(true, Ordering::Relaxed) {
            crate::log_dbg(&format!("mpv paint: {}", e));
        }
        return;
    }
    unsafe {
        // --- Render de libmpv en nuestro FBO (estado GL por defecto) ---
        let mut scissor_box = [0i32; 4];
        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut scissor_box);
        let scissor_on = gl.is_enabled(glow::SCISSOR_TEST);
        gl.disable(glow::SCISSOR_TEST);
        gl.disable(glow::BLEND);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::STENCIL_TEST);
        gl.use_program(None);
        gl.bind_vertex_array(None);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, None);

        let mut fbo = MpvOpenglFbo {
            fbo: state.fbo.0.get() as c_int,
            w,
            h,
            internal_format: glow::RGBA8 as c_int,
        };
        let mut block_for_target: c_int = 0;
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_OPENGL_FBO,
                data: &mut fbo as *mut _ as *mut c_void,
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: &mut block_for_target as *mut _ as *mut c_void,
            },
            MpvRenderParam {
                kind: 0,
                data: null_mut(),
            },
        ];
        let err = (shared.api.mpv_render_context_render)(rc, params.as_mut_ptr());
        if err < 0 && !shared.warned_render.swap(true, Ordering::Relaxed) {
            crate::log_dbg(&format!(
                "mpv_render_context_render error {}: {}",
                err,
                shared.api.err_str(err)
            ));
        }
        // --- Restaurar estado y dibujar la textura del vídeo en egui ---
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        if scissor_on {
            gl.scissor(scissor_box[0], scissor_box[1], scissor_box[2], scissor_box[3]);
            gl.enable(glow::SCISSOR_TEST);
        }
        gl.viewport(vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px);
        gl.disable(glow::BLEND);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.color_mask(true, true, true, true);
        gl.use_program(Some(state.prog));
        gl.bind_vertex_array(Some(state.vao));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(state.tex));
        if let Some(loc) = state.u_tex.as_ref() {
            gl.uniform_1_i32(Some(loc), 0);
        }
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.bind_vertex_array(None);
        gl.use_program(None);
    }
}

pub struct MpvOptions {
    pub referer: String,
    pub user_agent: String,
    pub cookie: String,
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', ""))
        .unwrap_or_else(|_| CString::new("").expect("cstring vacio"))
}

/// Instancia libmpv viva (un reproductor). Se destruye en Drop.
pub struct MpvPlayer {
    api: Arc<LibMpv>,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    shared: Arc<RenderShared>,
    _egui_ctx: Box<egui::Context>,
}

impl MpvPlayer {
    pub fn new(egui_ctx: egui::Context, opts: MpvOptions, url: &str) -> Result<Self, String> {
        let api = Arc::new(LibMpv::load()?);
        unsafe {
            let handle = (api.mpv_create)();
            if handle.is_null() {
                return Err("mpv_create devolvio NULL".to_string());
            }
            let set_opt = |k: &str, v: &str| -> Result<(), String> {
                let ck = cstr(k);
                let cv = cstr(v);
                let e = (api.mpv_set_option_string)(handle, ck.as_ptr(), cv.as_ptr());
                if e < 0 {
                    Err(format!("option {}: {}", k, api.err_str(e)))
                } else {
                    Ok(())
                }
            };
            let base_opts: [(&str, &str); 9] = [
                ("vo", "libmpv"),
                ("hwdec", "no"),
                ("osc", "no"),
                ("osd-level", "0"),
                ("input-default-bindings", "no"),
                ("input-vo-keyboard", "no"),
                ("idle", "yes"),
                ("keep-open", "no"),
                ("image-display-duration", "60"),
            ];
            for (k, v) in base_opts {
                if let Err(e) = set_opt(k, v) {
                    crate::log_dbg(&format!("mpv {}", e));
                }
            }
            if !opts.referer.is_empty() {
                let _ = set_opt("referrer", &opts.referer);
            }
            if !opts.user_agent.is_empty() {
                let _ = set_opt("user-agent", &opts.user_agent);
            }
            if !opts.cookie.is_empty() {
                let _ = set_opt("http-header-fields", &format!("Cookie: {}", opts.cookie));
            }
            let lvl = cstr("info");
            (api.mpv_request_log_messages)(handle, lvl.as_ptr());
            let e = (api.mpv_initialize)(handle);
            if e < 0 {
                let msg = format!("mpv_initialize: {}", api.err_str(e));
                (api.mpv_terminate_destroy)(handle);
                return Err(msg);
            }
            for (id, name, fmt) in [
                (1u64, "time-pos", MPV_FORMAT_DOUBLE),
                (2, "duration", MPV_FORMAT_DOUBLE),
                (3, "pause", MPV_FORMAT_FLAG),
                (4, "volume", MPV_FORMAT_DOUBLE),
            ] {
                let n = cstr(name);
                (api.mpv_observe_property)(handle, id, n.as_ptr(), fmt);
            }
            let api_type = cstr("opengl");
            let mut init = MpvOpenglInitParams {
                get_proc_address: Some(gl_get_proc),
                get_proc_address_ctx: null_mut(),
            };
            let mut params = [
                MpvRenderParam {
                    kind: MPV_RENDER_PARAM_API_TYPE,
                    data: api_type.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    kind: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                    data: &mut init as *mut _ as *mut c_void,
                },
                MpvRenderParam {
                    kind: 0,
                    data: null_mut(),
                },
            ];
            let mut rc: *mut MpvRenderContext = null_mut();
            let e = (api.mpv_render_context_create)(&mut rc, handle, params.as_mut_ptr());
            if e < 0 || rc.is_null() {
                let msg = format!(
                    "mpv_render_context_create: {} ({})",
                    api.err_str(e),
                    e
                );
                (api.mpv_terminate_destroy)(handle);
                return Err(msg);
            }
            let mut egui_box = Box::new(egui_ctx);
            let ctx_ptr: *mut egui::Context = &mut *egui_box as *mut egui::Context;
            (api.mpv_set_wakeup_callback)(handle, Some(wakeup_cb), ctx_ptr as *mut c_void);
            (api.mpv_render_context_set_update_callback)(
                rc,
                Some(wakeup_cb),
                ctx_ptr as *mut c_void,
            );
            let shared = Arc::new(RenderShared {
                api: api.clone(),
                render_ctx: AtomicPtr::new(rc),
                alive: AtomicBool::new(true),
                warned_render: AtomicBool::new(false),
                fbo: Mutex::new(None),
            });
            let p = MpvPlayer {
                api: api.clone(),
                handle,
                render_ctx: rc,
                shared,
                _egui_ctx: egui_box,
            };
            p.command(&["loadfile", url, "replace"])?;
            Ok(p)
        }
    }

    pub fn shared(&self) -> Arc<RenderShared> {
        self.shared.clone()
    }

    /// Libera los recursos GL (FBO/textura/shader) con el contexto actual
    /// activo. Debe llamarse antes de soltar el reproductor desde update().
    pub fn release_gl(&self) {
        if let Ok(mut g) = self.shared.fbo.lock() {
            let _ = g.take();
        }
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let cs: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = cs.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let e = unsafe { (self.api.mpv_command)(self.handle, ptrs.as_ptr()) };
        if e < 0 {
            let msg = format!("mpv command {:?}: {}", args, self.api.err_str(e));
            crate::log_dbg(&msg);
            Err(msg)
        } else {
            Ok(())
        }
    }

    pub fn set_property(&self, name: &str, value: &str) -> Result<(), String> {
        let n = cstr(name);
        let v = cstr(value);
        let e = unsafe { (self.api.mpv_set_property_string)(self.handle, n.as_ptr(), v.as_ptr()) };
        if e < 0 {
            let msg = format!("mpv set {}={}: {}", name, value, self.api.err_str(e));
            crate::log_dbg(&msg);
            Err(msg)
        } else {
            Ok(())
        }
    }

    pub fn set_pause(&self, pause: bool) {
        let _ = self.set_property("pause", if pause { "yes" } else { "no" });
    }

    pub fn seek_relative(&self, secs: f64) {
        let _ = self.command(&["seek", &format!("{:.3}", secs), "relative"]);
    }

    pub fn seek_absolute(&self, secs: f64) {
        let _ = self.command(&["seek", &format!("{:.3}", secs), "absolute"]);
    }

    pub fn set_volume(&self, v: f64) {
        let _ = self.set_property("volume", &format!("{:.1}", v));
    }

    /// Traduce los comandos JSON que ya usaba la app con mpv (IPC) a
    /// llamadas directas de libmpv, para no cambiar los llamadores.
    pub fn exec_json(&self, json: &str) {
        fn num_after(json: &str, key: &str) -> Option<f64> {
            let rest = json.split(key).nth(1)?;
            let tok = rest
                .trim_start()
                .trim_start_matches(|c: char| !(c.is_ascii_digit() || c == '-' || c == '.'))
                .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                .next()?;
            tok.parse::<f64>().ok()
        }
        if json.contains("\"seek\"") {
            let val = num_after(json, "\"seek\",");
            let relative = json.contains("relative");
            if let Some(v) = val {
                if relative {
                    self.seek_relative(v);
                } else {
                    self.seek_absolute(v);
                }
            }
        } else if json.contains("\"pause\"") {
            let target = json
                .split("\"pause\",")
                .nth(1)
                .map(|r| r.trim_start().starts_with("true"))
                .unwrap_or(false);
            self.set_pause(target);
        } else if json.contains("\"volume\"") {
            if let Some(v) = num_after(json, "\"volume\",") {
                self.set_volume(v);
            }
        } else if json.contains("\"fullscreen\"") {
            // La ventana es la propia app (egui): no hay ventana mpv que poner a pantalla completa.
        }
    }

    /// Drena los eventos pendientes de libmpv (sin bloquear). Devuelve
    /// eventos (time|duration|pause|volume|end, valor) y deja los logs en `logs`.
    pub fn poll_events(&self, logs: &mut Vec<String>) -> Vec<(String, f64)> {
        let mut out = Vec::new();
        unsafe {
            loop {
                let ev = (self.api.mpv_wait_event)(self.handle, 0.0);
                if ev.is_null() {
                    break;
                }
                let ev = &*ev;
                if ev.event_id == MPV_EVENT_NONE {
                    break;
                }
                match ev.event_id {
                    MPV_EVENT_PROPERTY_CHANGE => {
                        if ev.data.is_null() {
                            continue;
                        }
                        let p = &*(ev.data as *const MpvEventProperty);
                        if p.data.is_null() {
                            continue;
                        }
                        let (kind, val) = match ev.reply_userdata {
                            1 => ("time", prop_double(p.format, p.data)),
                            2 => ("duration", prop_double(p.format, p.data)),
                            3 => ("pause", prop_double(p.format, p.data)),
                            4 => ("volume", prop_double(p.format, p.data)),
                            _ => continue,
                        };
                        if let Some(v) = val {
                            if v.is_finite() {
                                out.push((kind.to_string(), v));
                            }
                        }
                    }
                    MPV_EVENT_LOG_MESSAGE => {
                        if ev.data.is_null() {
                            continue;
                        }
                        let m = &*(ev.data as *const MpvEventLogMessage);
                        let prefix = if m.prefix.is_null() {
                            ""
                        } else {
                            CStr::from_ptr(m.prefix).to_str().unwrap_or("")
                        };
                        let level = if m.level.is_null() {
                            ""
                        } else {
                            CStr::from_ptr(m.level).to_str().unwrap_or("")
                        };
                        let text = if m.text.is_null() {
                            ""
                        } else {
                            CStr::from_ptr(m.text).to_str().unwrap_or("")
                        };
                        logs.push(format!("[{}] {}: {}", level, prefix, text.trim_end()));
                    }
                    MPV_EVENT_END_FILE => {
                        if ev.data.is_null() {
                            continue;
                        }
                        let ef = &*(ev.data as *const MpvEventEndFile);
                        // EOF (0) o ERROR (4): cerrar reproductor. STOP/QUIT/REDIRECT se ignoran.
                        if ef.reason == 0 || ef.reason == 4 {
                            logs.push(format!(
                                "end-file reason={} error={}",
                                ef.reason, ef.error
                            ));
                            out.push(("end".to_string(), ef.reason as f64));
                        }
                    }
                    MPV_EVENT_SHUTDOWN => out.push(("end".to_string(), 3.0)),
                    _ => {}
                }
            }
        }
        out
    }
}

unsafe fn prop_double(format: c_int, data: *mut c_void) -> Option<f64> {
    match format {
        MPV_FORMAT_DOUBLE => Some(*(data as *const f64)),
        MPV_FORMAT_FLAG => Some(if *(data as *const c_int) != 0 { 1.0 } else { 0.0 }),
        _ => None,
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        self.shared.alive.store(false, Ordering::SeqCst);
        let _ = self
            .shared
            .render_ctx
            .swap(std::ptr::null_mut(), Ordering::SeqCst);
        unsafe {
            if !self.render_ctx.is_null() {
                (self.api.mpv_render_context_set_update_callback)(
                    self.render_ctx,
                    None,
                    null_mut(),
                );
                (self.api.mpv_render_context_free)(self.render_ctx);
                self.render_ctx = null_mut();
            }
            if !self.handle.is_null() {
                (self.api.mpv_set_wakeup_callback)(self.handle, None, null_mut());
                (self.api.mpv_terminate_destroy)(self.handle);
                self.handle = null_mut();
            }
        }
    }
}
