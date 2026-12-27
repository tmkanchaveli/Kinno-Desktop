//! Thin ABI subset checked against f6c116491, include/mpv/{client,render,render_gl}.h.
//! The bundled library is selected by absolute path and digest, never PATH or cwd.
use eframe::glow::{self, HasContext};
#[cfg(target_os = "macos")]
use libloading::os::unix::Library;
#[cfg(windows)]
use libloading::os::windows::Library;
#[cfg(windows)]
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_ulong, c_void},
    path::Path,
    ptr,
    sync::Arc,
};
#[cfg(windows)]
use windows_sys::Win32::{
    Graphics::OpenGL::wglGetProcAddress,
    System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    },
};

type Handle = *mut c_void;
#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    tag: u64,
    data: Handle,
}
#[repr(C)]
struct LogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    severity: c_int,
}
#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
    entry: i64,
    insert: i64,
    count: c_int,
}
#[repr(C)]
struct Param {
    kind: c_int,
    data: Handle,
}
impl Param {
    fn new<T>(kind: c_int, p: &mut T) -> Self {
        Self {
            kind,
            data: ptr::from_mut(p).cast(),
        }
    }
    const END: Self = Self {
        kind: 0,
        data: ptr::null_mut(),
    };
}
#[repr(C)]
struct GlInit {
    address: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    ctx: Handle,
}
#[repr(C)]
struct Fbo {
    fbo: i32,
    width: i32,
    height: i32,
    format: i32,
}

macro_rules! api {
    ($($name:ident($($arg:ty),*) -> $ret:ty),* $(,)?) => {
        #[allow(non_snake_case)]
        pub(super) struct Api {
            $($name:unsafe extern "C" fn($($arg),*) -> $ret,)*
            _library:Library
        }
        impl Api {
            unsafe fn bind(library:Library)->Result<Self,String> {
                // SAFETY: signatures and C calling convention match the exact pinned DLL.
                Ok(Self{$($name:unsafe{*library.get(concat!(stringify!($name),"\0").as_bytes()).map_err(|_|"Playback engine is missing a required function.")?},)*_library:library})
            }
        }
    }
}
api! {
    mpv_client_api_version()->c_ulong,
    mpv_create()->Handle,
    mpv_initialize(Handle)->c_int,
    mpv_terminate_destroy(Handle)->(),
    mpv_set_option_string(Handle,*const c_char,*const c_char)->c_int,
    mpv_command(Handle,*const *const c_char)->c_int,
    mpv_get_property_string(Handle,*const c_char)->*mut c_char,
    mpv_set_property_string(Handle,*const c_char,*const c_char)->c_int,
    mpv_free(Handle)->(),
    mpv_wait_event(Handle,f64)->*const Event,
    mpv_request_log_messages(Handle,*const c_char)->c_int,
    mpv_render_context_create(*mut Handle,Handle,*const Param)->c_int,
    mpv_render_context_free(Handle)->(),
    mpv_render_context_set_update_callback(Handle,Option<unsafe extern "C" fn(Handle)>,Handle)->(),
    mpv_render_context_update(Handle)->u64,
    mpv_render_context_render(Handle,*const Param)->c_int,
}
#[cfg(windows)]
const F6C116491: &str = "07c68bb211f23a218ded0a36eb12207dc3aeb44e5318ffca6ce9dcc7c3173906";
#[cfg(windows)]
pub const DIGEST: &str = F6C116491;
impl Api {
    pub fn load(path: &Path) -> Result<Arc<Self>, String> {
        #[cfg(target_os = "macos")]
        let library = {
            let image = crate::macos::libraries::Image::verified("libmpv.2.dylib")?;
            if image.path() != path { return Err("Use Kinno's bundled playback engine.".into()) }
            image.load()?
        };
        #[cfg(windows)]
        let library = Self::load_windows(path)?;
        // SAFETY: only the verified platform image can reach this binding.
        let api = unsafe { Self::bind(library)? };
        let v = unsafe { (api.mpv_client_api_version)() };
        if v >> 16 != 2 || v & 65535 < 5 {
            return Err("This playback engine needs client API 2.5.".into());
        }
        Ok(Arc::new(api))
    }

    #[cfg(windows)]
    fn load_windows(path: &Path) -> Result<Library, String> {
        use std::os::windows::fs::OpenOptionsExt;
        let path = path
            .canonicalize()
            .map_err(|_| "Playback engine missing. Restore libmpv-2.dll from the Kinno package.")?;
        // Refuse writes/deletion from digest check until Windows maps the DLL.
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .map_err(|_| "Can't open the playback engine.")?;
        let mut digest = Sha256::new();
        std::io::copy(&mut file, &mut digest).map_err(|_| "Can't read the playback engine.")?;
        if format!("{:x}", digest.finalize()) != DIGEST {
            return Err("Incompatible playback engine. Restore the bundled version.".into());
        }
        // SAFETY: trusted, pinned x64 image, local dependencies restricted to its directory and System32.
        let library = unsafe {
            Library::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|_| "Windows couldn't load the playback engine or one of its dependencies.")?;
        Ok(library)
    }
}
fn string(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| "Invalid control character.".into())
}
fn check(code: c_int, what: &str) -> Result<(), String> {
    if code < 0 {
        Err(format!("{what} (mpv {code})"))
    } else {
        Ok(())
    }
}
// A libmpv build without scripting does not register the corresponding
// switches. Disabling an absent feature is already satisfied. No other
// setting or error can be ignored, including attempts to enable scripting.
#[cfg(any(test, target_os = "macos"))]
fn absent_script_switch(code: c_int, key: &str, value: &str) -> bool {
    const MPV_ERROR_OPTION_NOT_FOUND: c_int = -5;
    code == MPV_ERROR_OPTION_NOT_FOUND
        && value == "no"
        && matches!(key, "load-scripts" | "osc" | "ytdl")
}

pub(super) enum Notice {
    Http(u16),
    Loaded,
    Playing,
    Finished,
    Failure(i32),
    Stop,
    Changed,
    AudioOutput,
    Overflow,
    Other,
}
pub(super) struct Core {
    api: Arc<Api>,
    ptr: Handle,
    // Keep the private directory pinned until mpv_terminate_destroy returns,
    // even during asynchronous retirement or an early renderer failure.
    _font: Option<Arc<crate::font_import::ActiveFont>>,
}
// SAFETY: libmpv's client API is thread safe. Only one worker ever reads events.
// The GL context is deliberately separate and never crosses the UI thread.
unsafe impl Send for Core {}
unsafe impl Sync for Core {}
impl Core {
    pub fn init(
        api: Arc<Api>,
        options: &[(&str, String)],
        font: Option<Arc<crate::font_import::ActiveFont>>,
    ) -> Result<Arc<Self>, String> {
        let ptr = unsafe { (api.mpv_create)() };
        if ptr.is_null() {
            return Err("Can't create the player.".into());
        }
        let this = Self {
            ptr,
            api,
            _font: font,
        };
        for (key, val) in options {
            let (k, v) = (string(key)?, string(val)?);
            let result = unsafe { (this.api.mpv_set_option_string)(ptr, k.as_ptr(), v.as_ptr()) };
            #[cfg(target_os = "macos")]
            if absent_script_switch(result, key, val) {
                continue;
            }
            check(result, &format!("Can't set {key}"))?;
        }
        check(
            unsafe { (this.api.mpv_initialize)(ptr) },
            "Can't initialize video",
        )?;
        Ok(Arc::new(this))
    }
    pub fn get(&self, name: &str) -> Option<String> {
        let name = string(name).ok()?;
        // SAFETY: libmpv owns the allocation. Copy bytes before freeing exactly once.
        unsafe {
            let val = (self.api.mpv_get_property_string)(self.ptr, name.as_ptr());
            if val.is_null() {
                return None;
            }
            let s = CStr::from_ptr(val).to_string_lossy().into_owned();
            (self.api.mpv_free)(val.cast());
            Some(s)
        }
    }
    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let (k, v) = (string(name)?, string(value)?);
        check(
            unsafe { (self.api.mpv_set_property_string)(self.ptr, k.as_ptr(), v.as_ptr()) },
            &format!("Can't change {name}"),
        )
    }
    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let c = args
            .iter()
            .map(|s| string(s))
            .collect::<Result<Vec<_>, _>>()?;
        let argv = c
            .iter()
            .map(|s| s.as_ptr())
            .chain([ptr::null()])
            .collect::<Vec<_>>();
        check(
            unsafe { (self.api.mpv_command)(self.ptr, argv.as_ptr()) },
            "Playback command failed",
        )
    }
    pub fn startup_warnings(&self, enable: bool) {
        let level = if enable { c"warn" } else { c"no" };
        // Diagnostic support must never be a prerequisite for playback.
        unsafe { (self.api.mpv_request_log_messages)(self.ptr, level.as_ptr()) };
    }
    pub fn next(&self) -> Option<Notice> {
        // SAFETY: all event data are copied here before the worker can call wait_event again.
        let ev = unsafe { (self.api.mpv_wait_event)(self.ptr, 0.).as_ref() }?;
        Some(match ev.id {
            0 => return None,
            1 => Notice::Stop,
            2 if !ev.data.is_null() => {
                // SAFETY: mpv_event_log_message and its strings are borrowed
                // until wait_event. Never copy a URL, header or server reply.
                let log = unsafe { &*ev.data.cast::<LogMessage>() };
                if !log.prefix.is_null() && !log.text.is_null()
                    && unsafe { CStr::from_ptr(log.prefix) } == c"ffmpeg"
                    && let Some(status) = super::startup::status(unsafe {
                        CStr::from_ptr(log.text).to_bytes()
                    })
                {
                    Notice::Http(status)
                } else {
                    Notice::Other
                }
            }
            8 => Notice::Loaded,
            21 => Notice::Playing,
            17 => Notice::Changed,
            18 => Notice::AudioOutput,
            24 => Notice::Overflow,
            7 if !ev.data.is_null() => {
                let end = unsafe { &*ev.data.cast::<EndFile>() };
                match end.reason {
                    0 => Notice::Finished,
                    4 => Notice::Failure(end.error),
                    2 | 3 => Notice::Stop,
                    _ => Notice::Other,
                }
            }
            _ => Notice::Other,
        })
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        unsafe { (self.api.mpv_terminate_destroy)(self.ptr) }
    }
}
#[cfg(target_os = "macos")]
unsafe extern "C" fn address(_: Handle, name: *const c_char) -> Handle {
    if name.is_null() { return ptr::null_mut() }
    // SAFETY: the system OpenGL framework is already linked by the window
    // backend. libmpv supplies a NUL-terminated symbol, valid for this call.
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, name) }
}
#[cfg(windows)]
unsafe extern "C" fn address(_: Handle, name: *const c_char) -> Handle {
    if name.is_null() {
        return ptr::null_mut();
    }
    // WGL resolves extension entry points, OpenGL32 exports the 1.1 core.
    unsafe {
        if let Some(p) = wglGetProcAddress(name.cast()) {
            let a = p as usize;
            if a > 3 && a != usize::MAX {
                return a as Handle;
            }
        }
        let dll = GetModuleHandleW(windows_sys::w!("opengl32.dll"));
        if dll.is_null() {
            return ptr::null_mut();
        }
        GetProcAddress(dll, name.cast()).map_or(ptr::null_mut(), |p| p as Handle)
    }
}
// The pinned revision submits a fence for each draw in opengl/libmpv_gl.c:85
// and opengl/context.c:220. Only the internal swap loop at context.c:274
// retires them. eframe owns presentation here, so that loop never runs.
// Basic control has no host-mapped uploads (vo_libmpv.c:201, ra_gl.c:503).
// Recheck both paths on a DLL or render mode change. See PLAYBACK.md.
#[cfg(windows)]
fn external_swap_only(digest: &str, version: Option<&str>, advanced: bool) -> bool {
    !advanced && digest == F6C116491 && version == Some("mpv v0.40.0-465-gf6c116491")
}
#[cfg(windows)]
unsafe extern "system" fn no_swap_fence(_: u32, _: u32) -> Handle {
    // A null result leaves the unused latency queue empty.
    ptr::null_mut()
}
#[cfg(windows)]
unsafe extern "C" fn basic_address(ctx: Handle, name: *const c_char) -> Handle {
    // SAFETY: forward the loader's original arguments. An unavailable symbol
    // stays unavailable. Only this embedded renderer receives the substitute.
    let native = unsafe { address(ctx, name) };
    if !native.is_null() && unsafe { CStr::from_ptr(name) } == c"glFenceSync" {
        no_swap_fence as *const () as Handle
    } else {
        native
    }
}
// mpv may call this on any of its threads, including during rendering. Never
// take a GL/egui lock, reenter mpv, dereference the UI, or unwind to C.
unsafe extern "C" fn update(opaque: Handle) {
    if opaque.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: Renderer owns this address until after unregister and free.
        let wake = unsafe { &*opaque.cast::<super::Wake>() };
        wake.notify();
    });
}
pub(super) struct Renderer {
    core: Arc<Core>,
    ctx: Handle,
    _signal: Box<super::Wake>,
}
impl Renderer {
    pub fn new(core: Arc<Core>, wake: super::Wake) -> Result<Self, String> {
        let mut advanced = 0i32;
        #[cfg(windows)]
        let external =
            external_swap_only(DIGEST, core.get("mpv-version").as_deref(), advanced != 0);
        let mut init = GlInit {
            #[cfg(target_os = "macos")]
            address,
            #[cfg(windows)]
            address: if external { basic_address } else { address },
            ctx: ptr::null_mut(),
        };
        let mut ctx = ptr::null_mut();
        let params = [
            Param {
                kind: 1,
                data: c"opengl".as_ptr().cast_mut().cast(),
            },
            Param::new(2, &mut init),
            Param::new(10, &mut advanced), // MPV_RENDER_PARAM_ADVANCED_CONTROL
            Param::END,
        ];
        // SAFETY: eframe's main window has its GL context current. The render context stays
        // on this thread and is freed before window destruction or the last Core is released.
        check(
            unsafe { (core.api.mpv_render_context_create)(&mut ctx, core.ptr, params.as_ptr()) },
            "OpenGL video output unavailable",
        )?;
        if ctx.is_null() {
            return Err("Invalid video surface.".into());
        }
        let mut signal = Box::new(wake);
        // SAFETY: stable allocation for the whole lifetime of the render context.
        unsafe {
            (core.api.mpv_render_context_set_update_callback)(
                ctx,
                Some(update),
                ptr::from_mut(&mut *signal).cast(),
            )
        }
        Ok(Self {
            core,
            ctx,
            _signal: signal,
        })
    }
    pub fn paint(&self, gl: &glow::Context, width: i32, height: i32) -> Result<bool, String> {
        if width <= 0 || height <= 0 {
            return Ok(false);
        }
        // SAFETY: invoked only from the current egui_glow paint pass. Leave egui's FBO
        // bound. egui_glow restores viewport, blending and scissoring after callbacks.
        unsafe {
            let new_frame = (self.core.api.mpv_render_context_update)(self.ctx) & 1 != 0;
            let mut dest = Fbo {
                fbo: gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING),
                width,
                height,
                format: 0,
            };
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.use_program(None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            let mut flip = 1i32;
            let mut block = 0i32;
            let params = [
                Param::new(3, &mut dest),
                Param::new(4, &mut flip),
                Param::new(12, &mut block),
                Param::END,
            ];
            let result = (self.core.api.mpv_render_context_render)(self.ctx, params.as_ptr());
            gl.bind_framebuffer(
                glow::FRAMEBUFFER,
                std::num::NonZeroU32::new(dest.fbo as u32).map(glow::NativeFramebuffer),
            );
            check(result, "Video rendering failed").map(|_| new_frame)
        }
    }
}
impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: all GL use has ceased. Deregister while the allocation is still live.
        unsafe {
            (self.core.api.mpv_render_context_set_update_callback)(self.ctx, None, ptr::null_mut());
            (self.core.api.mpv_render_context_free)(self.ctx)
        }
    }
}

#[test]
fn absent_player_options_are_only_optional_when_disabling_compiled_out_scripts() {
    for switch in ["load-scripts", "osc", "ytdl"] {
        assert!(absent_script_switch(-5, switch, "no"));
        assert!(!absent_script_switch(-5, switch, "yes"));
        for code in [-7, -6, -4, -1, 0] {
            assert!(!absent_script_switch(code, switch, "no"));
        }
    }
    for required in ["config", "terminal", "sub-fonts-dir", "vo", "hwdec", "network-timeout"] {
        assert!(!absent_script_switch(-5, required, "no"));
    }
}

#[cfg(test)]
#[test]
#[cfg(windows)]
fn only_pinned_basic_gl_uses_the_external_swap_workaround() {
    let version = Some("mpv v0.40.0-465-gf6c116491");
    assert!(external_swap_only(F6C116491, version, false));
    assert!(!external_swap_only("another build", version, false));
    assert!(!external_swap_only(F6C116491, version, true));
    assert!(!external_swap_only(F6C116491, Some("other"), false));
    assert!(!external_swap_only(F6C116491, None, false));
}
