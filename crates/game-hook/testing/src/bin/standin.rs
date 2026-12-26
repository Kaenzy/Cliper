//! Behaves like Minecraft Java Edition towards the hook: same window class, OpenGL, one thread for
//! window and pictures. The window is far outside every screen and never becomes active.
//!
//! Every picture carries its number in all of its rows, so a mix of two pictures is recognisable.
//! Options are plain words, and commands arrive line by line on standard input. It ends when that
//! closes, so nothing is left over when a test fails.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::io::BufRead;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering::*};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use windows::core::{s, w, BOOL, HSTRING, PCSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetDC, HDC};
use windows::Win32::Graphics::OpenGL::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const NOWHERE: i32 = -30_000;

macro_rules! gl {
    ($($name:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
        #[allow(non_snake_case, clippy::too_many_arguments)]
        mod gl { use super::*; $(pub unsafe fn $name($($a: $t),*) $(-> $r)? {
            static F: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
            if F.load(Relaxed).is_null() { F.store(proc(stringify!($name)), Relaxed); }
            std::mem::transmute::<*mut c_void, unsafe extern "system" fn($($t),*) $(-> $r)?>(F.load(Relaxed))($($a),*)
        })* }
    };
}

gl! {
    glCreateShader(k: u32) -> u32;
    glShaderSource(s: u32, n: i32, p: *const *const c_char, l: *const i32);
    glCompileShader(s: u32);
    glCreateProgram() -> u32;
    glAttachShader(p: u32, s: u32);
    glLinkProgram(p: u32);
    glGetProgramiv(p: u32, what: u32, v: *mut i32);
    glUseProgram(p: u32);
    glGetUniformLocation(p: u32, name: *const c_char) -> i32;
    glUniform4i(at: i32, a: i32, b: i32, c: i32, d: i32);
    glGenVertexArrays(n: i32, v: *mut u32);
    glBindVertexArray(v: u32);
    glGenFramebuffers(n: i32, v: *mut u32);
    glBindFramebuffer(t: u32, f: u32);
    glFramebufferTexture2D(t: u32, a: u32, tt: u32, tex: u32, l: i32);
    glGenRenderbuffers(n: i32, v: *mut u32);
    glBindRenderbuffer(t: u32, r: u32);
    glActiveTexture(t: u32);
    wglCreateContextAttribsARB(dc: HDC, share: HGLRC, attribs: *const i32) -> HGLRC;
    wglChoosePixelFormatARB(dc: HDC, i: *const i32, f: *const f32, n: u32, out: *mut i32, count: *mut u32) -> BOOL;
    wglSwapIntervalEXT(n: i32) -> BOOL;
}

fn proc(name: &str) -> *mut c_void {
    let name = CString::new(name).unwrap();
    unsafe { wglGetProcAddress(PCSTR(name.as_ptr().cast())) }.expect("OpenGL function missing") as *mut c_void
}

/// Colours by position, counted from the top left like the recording:
/// a one pixel frame in magenta, squares in the corners, bands with the picture's number, and a
/// colour ramp at the bottom.
const PICTURE: &str = "
uniform ivec4 u; // width, height, number, load
vec3 shade(vec2 at) {
    float x = floor(at.x), y = float(u.y) - 1.0 - floor(at.y), w = float(u.x), h = float(u.y);
    float burn = 0.0;
    for (int i = 0; i < u.w; i++) burn = fract(sin(burn + at.x * 0.013 + float(i)) * 43758.5);
    vec3 c;
    if (x < 1.0 || y < 1.0 || x > w - 1.5 || y > h - 1.5) c = vec3(1, 0, 1);
    else if (y < 24.0 && x < 24.0) c = vec3(1, 0, 0);
    else if (y < 24.0 && x > w - 25.0) c = vec3(0, 1, 0);
    else if (y > h - 25.0 && x < 24.0) c = vec3(0, 0, 1);
    else if (y > h - 25.0 && x > w - 25.0) c = vec3(1, 1, 0);
    else if (y > h - 25.0) c = vec3(x / w, 0.5, 1.0 - x / w);
    else {
        float bit = floor(x * 16.0 / w);
        c = vec3(mod(floor(float(u.z) / exp2(bit)), 2.0));
    }
    return c + vec3(burn * 0.000001);
}
";

struct Options {
    core: bool,
    samples: i32,
    srgb: bool,
    software: bool,
    /// Checks after every swap that nothing of the game's OpenGL state changed.
    state: bool,
    overlay: String,
    size: (i32, i32),
}

/// One window with its context, as GLFW makes them.
struct Window {
    handle: HWND,
    dc: HDC,
    context: HGLRC,
    uniform: i32,
    core: bool,
    traps: Option<Traps>,
}

unsafe extern "system" fn procedure(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

/// The option `title=`, with `_` for spaces.
fn title() -> HSTRING {
    let given = std::env::args().find_map(|a| Some(a.strip_prefix("title=")?.replace('_', " ")));
    given.unwrap_or("Cliper test".into()).into()
}

unsafe fn make_window(size: (i32, i32)) -> (HWND, HDC) {
    let instance = GetModuleHandleW(None).unwrap().into();
    let class = WNDCLASSW { style: CS_OWNDC, lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: w!("GLFW30"), ..Default::default() };
    RegisterClassW(&class);
    let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    let h = CreateWindowExW(ex, w!("GLFW30"), &title(), WS_POPUP, NOWHERE, NOWHERE, size.0, size.1, None, None, Some(instance), None).unwrap();
    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    (h, GetDC(Some(h)))
}

unsafe fn set_format(dc: HDC, index: i32) {
    let mut d = PIXELFORMATDESCRIPTOR { nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16, nVersion: 1, ..Default::default() };
    DescribePixelFormat(dc, index, d.nSize as u32, Some(&mut d));
    SetPixelFormat(dc, index, &d).unwrap();
}

/// Modern pixel formats and contexts can only be asked for with a context at hand.
unsafe fn load_modern() {
    let (_, dc) = make_window((64, 64));
    let d = PIXELFORMATDESCRIPTOR {
        nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
        nVersion: 1,
        dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
        cColorBits: 32,
        ..Default::default()
    };
    set_format(dc, ChoosePixelFormat(dc, &d));
    let c = wglCreateContext(dc).unwrap();
    wglMakeCurrent(dc, c).unwrap();
}

impl Window {
    unsafe fn new(o: &Options) -> Window {
        let (handle, dc) = make_window(o.size);
        if o.software {
            // Windows' own OpenGL 1.1, which every PC has and which can share nothing.
            let d = |i| {
                let mut d = PIXELFORMATDESCRIPTOR::default();
                DescribePixelFormat(dc, i, size_of_val(&d) as u32, Some(&mut d));
                d
            };
            let count = DescribePixelFormat(dc, 1, 0, None);
            let wanted = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER | PFD_GENERIC_FORMAT;
            let i = (1..=count).find(|i| d(*i).dwFlags & (wanted | PFD_GENERIC_ACCELERATED) == wanted && d(*i).cColorBits == 32).unwrap();
            set_format(dc, i);
            let context = wglCreateContext(dc).unwrap();
            wglMakeCurrent(dc, context).unwrap();
            return Window { handle, dc, context, uniform: -1, core: false, traps: None };
        }
        // Draw to window, OpenGL, double buffer, full acceleration, 32 bit colour, samples, sRGB.
        let wanted = [
            0x2001, 1, 0x2010, 1, 0x2011, 1, 0x2003, 0x2027, 0x2014, 24, 0x201B, 8,
            0x2041, (o.samples > 0) as i32, 0x2042, o.samples, 0x20A9, o.srgb as i32, 0,
        ];
        let (mut format, mut count) = (0, 0);
        assert!(gl::wglChoosePixelFormatARB(dc, wanted.as_ptr(), std::ptr::null(), 1, &mut format, &mut count).as_bool() && count > 0);
        set_format(dc, format);
        let mut w = Window { handle, dc, context: HGLRC::default(), uniform: 0, core: o.core, traps: None };
        w.make_context(o.state);
        w
    }

    /// The core contexts of today's Minecraft are 3.2 forward compatible, old ones have no wish.
    unsafe fn make_context(&mut self, state: bool) {
        self.context = if self.core {
            gl::wglCreateContextAttribsARB(self.dc, HGLRC::default(), [0x2091, 3, 0x2092, 2, 0x9126, 1, 0x2094, 2, 0].as_ptr())
        } else {
            wglCreateContext(self.dc).unwrap()
        };
        wglMakeCurrent(self.dc, self.context).unwrap();
        let _ = gl::wglSwapIntervalEXT(0);
        let (vertex, fragment) = if self.core {
            let mut v = 0;
            gl::glGenVertexArrays(1, &mut v);
            gl::glBindVertexArray(v);
            (
                "#version 150 core\nvoid main() { gl_Position = vec4(gl_VertexID == 1 ? 3 : -1, gl_VertexID == 2 ? 3 : -1, 0, 1); }".to_string(),
                format!("#version 150 core\nout vec4 color;\n{PICTURE}\nvoid main() {{ color = vec4(shade(gl_FragCoord.xy), 1); }}"),
            )
        } else {
            (
                "#version 120\nvoid main() { gl_Position = gl_Vertex; }".to_string(),
                format!("#version 120\n{PICTURE}\nvoid main() {{ gl_FragColor = vec4(shade(gl_FragCoord.xy), 1.0); }}"),
            )
        };
        let program = gl::glCreateProgram();
        for (kind, text) in [(0x8B31, vertex), (0x8B30, fragment)] {
            let s = gl::glCreateShader(kind);
            let text = CString::new(text).unwrap();
            gl::glShaderSource(s, 1, &text.as_ptr(), std::ptr::null());
            gl::glCompileShader(s);
            gl::glAttachShader(program, s);
        }
        gl::glLinkProgram(program);
        let mut linked = 0;
        gl::glGetProgramiv(program, 0x8B82, &mut linked);
        assert_eq!(linked, 1, "the shader does not work");
        gl::glUseProgram(program);
        self.uniform = gl::glGetUniformLocation(program, c"u".as_ptr());
        self.traps = state.then(|| Traps::new());
    }

    unsafe fn draw(&self, number: u32, load: i32) {
        let mut r = RECT::default();
        let _ = GetClientRect(self.handle, &mut r);
        glViewport(0, 0, r.right, r.bottom);
        if self.uniform < 0 {
            glClearColor(1.0, 0.0, 0.0, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            return;
        }
        gl::glUniform4i(self.uniform, r.right, r.bottom, (number & 0xFFFF) as i32, load);
        if self.core {
            glDrawArrays(GL_TRIANGLES, 0, 3);
        } else {
            glRecti(-1, -1, 1, 1);
        }
    }
}

/// Unusual settings, left in place while a picture is shown, to notice any that we fail to restore.
struct Traps {
    framebuffers: [u32; 2],
    renderbuffer: u32,
    texture: u32,
}

const WATCHED: [u32; 12] = [
    0x8CAA, 0x8CA6, 0x0C02, 0x8CA7, 0x8069, 0x84E0, 0x8B8D, 0x0C01, 0x85B5, 0x88ED, 0x88EF, 0x8894,
];
const SWITCHES: [u32; 3] = [0x0C11, 0x8DB9, 0x0BE2];

impl Traps {
    unsafe fn new() -> Traps {
        let mut t = Traps { framebuffers: [0; 2], renderbuffer: 0, texture: 0 };
        gl::glGenFramebuffers(2, t.framebuffers.as_mut_ptr());
        gl::glGenRenderbuffers(1, &mut t.renderbuffer);
        glGenTextures(1, &mut t.texture);
        gl::glActiveTexture(0x84C3);
        glBindTexture(GL_TEXTURE_2D, t.texture);
        glTexImage2D(GL_TEXTURE_2D, 0, 0x8058, 16, 16, 0, GL_RGBA, GL_UNSIGNED_BYTE, std::ptr::null());
        for f in t.framebuffers {
            gl::glBindFramebuffer(0x8D40, f);
            gl::glFramebufferTexture2D(0x8D40, 0x8CE0, GL_TEXTURE_2D, t.texture, 0);
        }
        gl::glBindFramebuffer(0x8D40, 0);
        t
    }

    unsafe fn set(&self) {
        glReadBuffer(GL_FRONT);
        gl::glBindFramebuffer(0x8CA8, self.framebuffers[0]);
        gl::glBindFramebuffer(0x8CA9, self.framebuffers[1]);
        gl::glBindRenderbuffer(0x8D41, self.renderbuffer);
        glScissor(3, 4, 5, 6);
        SWITCHES.iter().for_each(|s| glEnable(*s));
    }

    unsafe fn read() -> Vec<i32> {
        let mut v = [0; 16];
        let mut all: Vec<i32> = WATCHED.iter().map(|w| { glGetIntegerv(*w, v.as_mut_ptr()); v[0] }).collect();
        all.extend(SWITCHES.iter().map(|s| glIsEnabled(*s) as i32));
        glGetIntegerv(GL_SCISSOR_BOX, v.as_mut_ptr());
        all.extend(&v[..4]);
        // The read buffer of the window itself is a setting of its own.
        gl::glBindFramebuffer(0x8CA8, 0);
        glGetIntegerv(GL_READ_BUFFER, v.as_mut_ptr());
        all.push(v[0]);
        gl::glBindFramebuffer(0x8CA8, all[0] as u32);
        all.push(glGetError() as i32);
        all
    }

    unsafe fn clear(&self) {
        gl::glBindFramebuffer(0x8D40, 0);
        SWITCHES.iter().for_each(|s| glDisable(*s));
    }
}

/// Another program's overlay: a detour of its own on the same function.
static OTHERS: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static OVERLAID: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn overlay(dc: HDC) -> BOOL {
    OVERLAID.fetch_add(1, Relaxed);
    std::mem::transmute::<*mut c_void, unsafe extern "system" fn(HDC) -> BOOL>(OTHERS.load(Acquire))(dc)
}

unsafe fn add_overlay() {
    let gl = GetModuleHandleW(w!("opengl32.dll")).unwrap();
    let swap = GetProcAddress(gl, s!("wglSwapBuffers")).unwrap() as *mut c_void;
    OTHERS.store(minhook::MinHook::create_hook(swap, overlay as *mut c_void).unwrap(), Release);
    minhook::MinHook::enable_hook(swap).unwrap();
}

fn commands() -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
        std::process::exit(0);
    });
    rx
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let set: HashMap<&str, &str> = args.iter().map(|a| a.split_once('=').unwrap_or((a, ""))).collect();
    let number = |k: &str, d: i32| set.get(k).map_or(d, |v| v.parse().unwrap());
    let o = Options {
        core: set.contains_key("core"),
        samples: number("samples", 0),
        srgb: set.contains_key("srgb"),
        software: set.contains_key("software"),
        state: set.contains_key("state"),
        overlay: set.get("overlay").unwrap_or(&"").to_string(),
        size: (number("width", 1280), number("height", 720)),
    };
    unsafe { run(o, number("fps", 0), number("load", 0), number("swaps", 1), number("cpu", 0), set.contains_key("still")) }
}

unsafe fn run(o: Options, mut fps: i32, mut load: i32, mut swaps: i32, cpu: i32, still: bool) {
    let rx = commands();
    if still {
        // A game that draws with something else than OpenGL.
        let (h, _) = make_window(o.size);
        println!("window {}", h.0 as isize);
        loop {
            pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    load_modern();
    let mut w = Window::new(&o);
    if o.overlay == "before" {
        add_overlay();
    }
    // Java has dozens of threads. The NVIDIA driver holds one swap up for 80 ms when it meets the
    // first one besides the drawing thread, and that must not be blamed on the hook.
    for _ in 0..20 {
        std::thread::spawn(|| std::thread::sleep(Duration::from_secs(100_000)));
        w.draw(0, 0);
        let _ = SwapBuffers(w.dc);
    }
    println!("window {}", w.handle.0 as isize);
    let mut second: Option<Window> = None;
    let mut second_first = false;
    let draw_second = |second: &Option<Window>, w: &Window| {
        if let Some(s) = second {
            wglMakeCurrent(s.dc, s.context).unwrap();
            s.draw(0, 0);
            let _ = SwapBuffers(s.dc);
            wglMakeCurrent(w.dc, w.context).unwrap();
        }
    };
    let (mut n, mut spoiled) = (0u32, 0u64);
    let (mut since, mut count, mut worst, mut last) = (Instant::now(), 0u64, 0.0f64, Instant::now());
    let (mut in_swap, mut shown) = (Duration::ZERO, Instant::now());
    loop {
        pump();
        for line in rx.try_iter() {
            let word: Vec<&str> = line.split(' ').collect();
            let value = |i: usize| word[i].parse::<i32>().unwrap();
            match word[0] {
                "fps" => fps = value(1),
                "burn" => load = value(1),
                "swaps" => swaps = value(1),
                "resize" => SetWindowPos(w.handle, None, NOWHERE, NOWHERE, value(1), value(2), SWP_NOACTIVATE | SWP_NOZORDER).unwrap(),
                "overlay" => add_overlay(),
                "context" => {
                    // The way GLFW does it: not current any more when it is deleted.
                    let _ = wglMakeCurrent(HDC::default(), HGLRC::default());
                    wglDeleteContext(w.context).unwrap();
                    w.make_context(o.state);
                }
                "context-current" => {
                    wglDeleteContext(w.context).unwrap();
                    w.make_context(o.state);
                }
                "context-kept" => w.make_context(o.state),
                "second" | "second-first" => {
                    second_first = word[0] == "second-first";
                    second = Some(Window::new(&o));
                    wglMakeCurrent(w.dc, w.context).unwrap();
                }
                "measure" => {
                    let dll = GetModuleHandleW(w!("cliper_game_hook.dll")).unwrap();
                    let f = GetProcAddress(dll, s!("cliper_measure")).unwrap();
                    let f: unsafe extern "system" fn(HDC, i64) -> f64 = std::mem::transmute(f);
                    println!("measured {}", f(w.dc, value(1) as i64));
                }
                "hang" => std::thread::sleep(Duration::from_millis(value(1) as u64)),
                "crash" => {
                    let _ = TerminateProcess(GetCurrentProcess(), 3);
                }
                "quit" => {
                    let _ = wglMakeCurrent(HDC::default(), HGLRC::default());
                    let _ = wglDeleteContext(w.context);
                    let _ = DestroyWindow(w.handle);
                    println!("bye");
                    return;
                }
                "stats" => {
                    let secs = since.elapsed().as_secs_f64();
                    let (mut created, mut exited, mut kernel, mut user) = Default::default();
                    let _ = GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user);
                    let ms = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000.0;
                    println!(
                        "stats fps={:.2} worst_ms={worst:.2} swap_us={:.2} number={n} spoiled={spoiled} overlaid={} cpu_ms={:.1}",
                        count as f64 / secs,
                        in_swap.as_secs_f64() * 1e6 / (count.max(1) as f64),
                        OVERLAID.load(Relaxed),
                        ms(kernel) + ms(user),
                    );
                    (since, count, worst, shown, in_swap) = (Instant::now(), 0, 0.0, Instant::now(), Duration::ZERO);
                }
                other => panic!("unknown command {other}"),
            }
        }
        n = n.wrapping_add(1);
        // The game's own work, in microseconds.
        let work = Instant::now() + Duration::from_micros(cpu as u64);
        while Instant::now() < work {
            std::hint::spin_loop();
        }
        w.draw(n, load);
        // Both windows are drawn, and the other one is shown just before this one.
        if second_first {
            draw_second(&second, &w);
        }
        let before = w.traps.as_ref().map(|t| {
            t.set();
            Traps::read()
        });
        let started = Instant::now();
        for _ in 0..swaps {
            let _ = SwapBuffers(w.dc);
        }
        in_swap += started.elapsed();
        if let (Some(t), Some(b)) = (&w.traps, before) {
            let after = Traps::read();
            if after != b {
                spoiled += 1;
                eprintln!("state changed: {b:x?} -> {after:x?}");
            }
            t.clear();
        }
        if !second_first {
            draw_second(&second, &w);
        }
        count += 1;
        worst = worst.max(shown.elapsed().as_secs_f64() * 1000.0);
        shown = Instant::now();
        if fps > 0 {
            let next = last + Duration::from_secs_f64(1.0 / fps as f64);
            let left = next.saturating_duration_since(Instant::now());
            if left > Duration::from_millis(2) {
                std::thread::sleep(left - Duration::from_millis(2));
            }
            while Instant::now() < next {
                std::hint::spin_loop();
            }
            last = next.max(Instant::now() - Duration::from_millis(50));
        } else {
            last = Instant::now();
        }
    }
}

unsafe fn pump() {
    let mut m = MSG::default();
    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
        DispatchMessageW(&m);
    }
}
