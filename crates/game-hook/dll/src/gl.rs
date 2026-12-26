//! The few OpenGL functions we use. Found at run time, so that this DLL never brings OpenGL into a
//! game that does without it.

use cliper_hook_link::Reason;
use std::ffi::{c_char, c_void, CStr};
use windows::core::{s, w, BOOL, PCSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::Graphics::OpenGL::HGLRC;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

pub const BACK: u32 = 0x0405;
pub const COLOR: u32 = 0x4000;
pub const NEAREST: u32 = 0x2600;
pub const TEXTURE_2D: u32 = 0x0DE1;
pub const RGBA8: u32 = 0x8058;
pub const SCISSOR_TEST: u32 = 0x0C11;
pub const FRAMEBUFFER_SRGB: u32 = 0x8DB9;
pub const READ_BUFFER: u32 = 0x0C02;
pub const READ_FRAMEBUFFER: u32 = 0x8CA8;
pub const DRAW_FRAMEBUFFER: u32 = 0x8CA9;
pub const READ_FRAMEBUFFER_BINDING: u32 = 0x8CAA;
pub const DRAW_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
pub const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
pub const COLOR_ATTACHMENT0: u32 = 0x8CE0;
pub const RENDERBUFFER: u32 = 0x8D41;
pub const RENDERBUFFER_BINDING: u32 = 0x8CA7;
pub const SAMPLE_BUFFERS: u32 = 0x80A8;
const RENDERER: u32 = 0x1F01;
const GL_VERSION: u32 = 0x1F02;
const EXTENSIONS: u32 = 0x1F03;
const NUM_EXTENSIONS: u32 = 0x821D;
const DEVICE_LUID: u32 = 0x9599;

type Proc = unsafe extern "system" fn() -> isize;

macro_rules! functions {
    ($($field:ident = $name:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Gl { $(pub $field: unsafe extern "system" fn($($arg),*) $(-> $ret)?),* }

        impl Gl {
            /// `None` if the driver lacks one of them. Needs a current OpenGL context.
            unsafe fn load() -> Option<Gl> {
                Some(Gl { $($field: std::mem::transmute::<Proc, unsafe extern "system" fn($($arg),*) $(-> $ret)?>(find(s!($name))?)),* })
            }
        }
    };
}

functions! {
    get_error = "glGetError": fn() -> u32;
    get_integer = "glGetIntegerv": fn(u32, *mut i32);
    get_string = "glGetString": fn(u32) -> *const c_char;
    get_string_i = "glGetStringi": fn(u32, u32) -> *const c_char;
    is_enabled = "glIsEnabled": fn(u32) -> u8;
    enable = "glEnable": fn(u32);
    disable = "glDisable": fn(u32);
    read_buffer = "glReadBuffer": fn(u32);
    gen_textures = "glGenTextures": fn(i32, *mut u32);
    delete_textures = "glDeleteTextures": fn(i32, *const u32);
    gen_framebuffers = "glGenFramebuffers": fn(i32, *mut u32);
    delete_framebuffers = "glDeleteFramebuffers": fn(i32, *const u32);
    bind_framebuffer = "glBindFramebuffer": fn(u32, u32);
    framebuffer_texture = "glFramebufferTexture2D": fn(u32, u32, u32, u32, i32);
    framebuffer_renderbuffer = "glFramebufferRenderbuffer": fn(u32, u32, u32, u32);
    check_framebuffer = "glCheckFramebufferStatus": fn(u32) -> u32;
    gen_renderbuffers = "glGenRenderbuffers": fn(i32, *mut u32);
    delete_renderbuffers = "glDeleteRenderbuffers": fn(i32, *const u32);
    bind_renderbuffer = "glBindRenderbuffer": fn(u32, u32);
    renderbuffer_storage = "glRenderbufferStorage": fn(u32, u32, i32, i32);
    blit = "glBlitFramebuffer": fn(i32, i32, i32, i32, i32, i32, i32, i32, u32, u32);
    open_device = "wglDXOpenDeviceNV": fn(*mut c_void) -> HANDLE;
    close_device = "wglDXCloseDeviceNV": fn(HANDLE) -> BOOL;
    register = "wglDXRegisterObjectNV": fn(HANDLE, *mut c_void, u32, u32, u32) -> HANDLE;
    unregister = "wglDXUnregisterObjectNV": fn(HANDLE, HANDLE) -> BOOL;
    lock = "wglDXLockObjectsNV": fn(HANDLE, i32, *const HANDLE) -> BOOL;
    unlock = "wglDXUnlockObjectsNV": fn(HANDLE, i32, *const HANDLE) -> BOOL;
}

/// Newer functions come from the driver, the original ones from opengl32.
unsafe fn find(name: PCSTR) -> Option<Proc> {
    let gl = GetModuleHandleW(w!("opengl32.dll")).ok()?;
    let ask: unsafe extern "system" fn(PCSTR) -> isize = std::mem::transmute(GetProcAddress(gl, s!("wglGetProcAddress"))?);
    match ask(name) {
        // Some drivers answer with small numbers instead of nothing.
        -1..=3 => GetProcAddress(gl, name),
        p => Some(std::mem::transmute::<isize, Proc>(p)),
    }
}

unsafe fn text(p: *const c_char) -> String {
    match p.is_null() {
        true => String::new(),
        false => CStr::from_ptr(p).to_string_lossy().into_owned(),
    }
}

impl Gl {
    /// Everything we need, or the reason it is missing.
    pub unsafe fn open(dc: HDC) -> Result<Gl, Reason> {
        // First of all the version: the other functions only exist from 3.0 on. Older games get the
        // newest version too, as the driver hands it to everyone who does not ask for a certain one.
        let get_string: unsafe extern "system" fn(u32) -> *const c_char =
            std::mem::transmute(find(s!("glGetString")).ok_or(Reason::OldOpenGl)?);
        let version = text(get_string(GL_VERSION));
        let major: u32 = version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0);
        if major < 3 || fails!("version") {
            return Err(Reason::OldOpenGl);
        }
        let list: unsafe extern "system" fn(HDC) -> *const c_char =
            std::mem::transmute(find(s!("wglGetExtensionsStringARB")).ok_or(Reason::NoInterop)?);
        // The first edition of the extension only knows Direct3D 9.
        if !text(list(dc)).split(' ').any(|e| e == "WGL_NV_DX_interop2") || fails!("interop") {
            return Err(Reason::NoInterop);
        }
        Gl::load().ok_or(Reason::NoInterop)
    }

    pub unsafe fn integer(&self, what: u32) -> i32 {
        let mut v = 0;
        (self.get_integer)(what, &mut v);
        v
    }

    pub unsafe fn renderer(&self) -> String {
        text((self.get_string)(RENDERER))
    }

    /// Windows' number for the chip this context draws with, if the driver tells.
    pub unsafe fn luid(&self) -> Option<u64> {
        let known = (0..self.integer(NUM_EXTENSIONS) as u32).any(|i| {
            let e = (self.get_string_i)(EXTENSIONS, i);
            !e.is_null() && CStr::from_ptr(e) == c"GL_EXT_memory_object_win32"
        });
        if !known || fails!("luid") {
            return None;
        }
        let get: unsafe extern "system" fn(u32, *mut u8) = std::mem::transmute(find(s!("glGetUnsignedBytevEXT"))?);
        let mut luid = [0; 8];
        get(DEVICE_LUID, luid.as_mut_ptr());
        Some(u64::from_le_bytes(luid)).filter(|l| *l != 0)
    }
}

/// The current context of this thread and its drawing surface.
pub unsafe fn current() -> (HDC, HGLRC) {
    let Ok(gl) = GetModuleHandleW(w!("opengl32.dll")) else { return Default::default() };
    let (Some(dc), Some(context)) = (GetProcAddress(gl, s!("wglGetCurrentDC")), GetProcAddress(gl, s!("wglGetCurrentContext"))) else {
        return Default::default();
    };
    (HDC(dc() as _), HGLRC(context() as _))
}

pub unsafe fn make_current(dc: HDC, context: HGLRC) -> bool {
    let make = GetModuleHandleW(w!("opengl32.dll")).ok().and_then(|gl| GetProcAddress(gl, s!("wglMakeCurrent")));
    make.is_some_and(|f| std::mem::transmute::<Proc, unsafe extern "system" fn(HDC, HGLRC) -> BOOL>(f)(dc, context).as_bool())
}
