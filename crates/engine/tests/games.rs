//! Records stand-ins for games. Their windows are "cloaked": Windows treats them like any other,
//! but does not show them. So these tests can neither be seen nor heard. They need a graphics chip
//! and a signed-in desktop: `cargo test --release --test games -- --ignored --test-threads=1`

use cliper_engine::audio::{AudioSettings, MicChoice, Sound};
use cliper_engine::capture::{self, Grab, Witness};
use cliper_engine::clock::{now, Ticker, SECOND};
use cliper_engine::engine::{Config, Engine, Target, LEVELS};
use cliper_engine::route::Route;
use cliper_engine::{gpu, sysinfo, ComGuard};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{mpsc, Arc};
use std::thread::{sleep, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{w, Interface, BOOL, PCSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{GetDC, HDC};
use windows::Win32::Graphics::OpenGL::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn secs(s: f64) -> Duration {
    Duration::from_secs_f64(s)
}

// ---------------------------------------------------------------------------------------------
// The stand-in game: its upper half shows the number of the frame as 16 black or white bars, its
// lower half a red, a green, a blue and a grey field.

#[derive(Clone, Copy, Debug, PartialEq)]
enum Api {
    Direct3D,
    /// Like Minecraft: a GLFW window with OpenGL.
    OpenGl,
}

/// The number of the frame drawn last. Later games count on where the last one was, so that a clip
/// of two games is in order too.
static DRAWN: AtomicU32 = AtomicU32::new(0);

struct Game {
    window: isize,
    frozen: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Game {
    fn start(api: Api, size: (i32, i32)) -> Game {
        let (frozen, stop) = <(Arc<AtomicBool>, Arc<AtomicBool>)>::default();
        let (tx, rx) = mpsc::channel();
        let (f, s) = (frozen.clone(), stop.clone());
        let thread = std::thread::spawn(move || unsafe {
            let window = window(size);
            let mut canvas: Box<dyn Canvas> = if api == Api::OpenGl { Box::new(OpenGl::new(window)) } else { Box::new(Direct3D::new(window)) };
            canvas.draw(DRAWN.load(SeqCst));
            tx.send(window.0 as isize).unwrap();
            while !s.load(SeqCst) {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                if !f.load(SeqCst) {
                    canvas.draw(DRAWN.fetch_add(1, SeqCst) + 1);
                }
                sleep(secs(0.004)); // about 200 frames per second
            }
            drop(canvas);
            let _ = DestroyWindow(window);
        });
        Game { window: rx.recv().unwrap(), frozen, stop, thread: Some(thread) }
    }

    fn target(&self) -> Target {
        Target { window: Some(self.window), ..Default::default() }
    }

    fn resize(&self, w: i32, h: i32) {
        unsafe { SetWindowPos(HWND(self.window as _), None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap() };
    }

    fn show(&self, on: bool) {
        let _ = unsafe { ShowWindow(HWND(self.window as _), if on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }

    /// A menu, for example: the game runs, but its picture stands still.
    fn freeze(&self, on: bool) {
        self.frozen.store(on, SeqCst);
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        let _ = self.thread.take().unwrap().join();
    }
}

unsafe fn window(size: (i32, i32)) -> HWND {
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }
    let class = WNDCLASSW { style: CS_OWNDC, lpfnWndProc: Some(proc), lpszClassName: w!("GLFW30"), ..Default::default() };
    RegisterClassW(&class);
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.lpszClassName, w!("Stand-in game"), WS_POPUP, 0, 0, size.0, size.1, None, None, None, None).unwrap();
    let hidden = BOOL::from(true);
    DwmSetWindowAttribute(h, DWMWA_CLOAK, (&raw const hidden).cast(), 4).unwrap();
    SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW).unwrap();
    h
}

trait Canvas {
    unsafe fn draw(&mut self, n: u32);
}

/// Calls `fill` with an area (left, top, right, bottom, from 0 to 1) and a colour.
fn pattern(n: u32, mut fill: impl FnMut([f32; 4], [f32; 4])) {
    for bit in 0..16 {
        let v = (n >> (15 - bit) & 1) as f32;
        fill([bit as f32 / 16.0, 0.0, (bit + 1) as f32 / 16.0, 0.5], [v, v, v, 1.0]);
    }
    for (i, c) in [[0.8, 0.1, 0.1], [0.1, 0.7, 0.1], [0.1, 0.1, 0.8], [0.5, 0.5, 0.5]].iter().enumerate() {
        fill([i as f32 / 4.0, 0.5, (i + 1) as f32 / 4.0, 1.0], [c[0], c[1], c[2], 1.0]);
    }
}

fn client(window: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    unsafe { GetClientRect(window, &mut r).unwrap() };
    (r.right as u32, r.bottom as u32)
}

struct Direct3D {
    window: HWND,
    chain: IDXGISwapChain1,
    device: ID3D11Device,
    ctx: ID3D11DeviceContext1,
    size: (u32, u32),
}

impl Direct3D {
    unsafe fn new(window: HWND) -> Direct3D {
        let (mut device, mut ctx) = (None, None);
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)).unwrap();
        let device: ID3D11Device = device.unwrap();
        let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>().unwrap().GetAdapter().unwrap().GetParent().unwrap();
        let size = client(window);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
            ..Default::default()
        };
        let chain = factory.CreateSwapChainForHwnd(&device, window, &desc, None, None).unwrap();
        Direct3D { window, chain, device, ctx: ctx.unwrap().cast().unwrap(), size }
    }
}

impl Canvas for Direct3D {
    unsafe fn draw(&mut self, n: u32) {
        let size = client(self.window);
        if size != self.size && size.0 > 0 {
            self.size = size;
            self.chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING).unwrap();
        }
        let back: ID3D11Texture2D = self.chain.GetBuffer(0).unwrap();
        let mut view = None;
        self.device.CreateRenderTargetView(&back, None, Some(&mut view)).unwrap();
        let (view, (w, h)) = (view.unwrap(), (self.size.0 as f32, self.size.1 as f32));
        pattern(n, |a, c| self.ctx.ClearView(&view, &c, Some(&[RECT { left: (a[0] * w) as i32, top: (a[1] * h) as i32, right: (a[2] * w) as i32, bottom: (a[3] * h) as i32 }])));
        let _ = self.chain.Present(0, DXGI_PRESENT_ALLOW_TEARING);
    }
}

struct OpenGl {
    window: HWND,
    dc: HDC,
    context: HGLRC,
}

impl OpenGl {
    unsafe fn new(window: HWND) -> OpenGl {
        let dc = GetDC(Some(window));
        let format = PIXELFORMATDESCRIPTOR {
            nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
            nVersion: 1,
            dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            iPixelType: PFD_TYPE_RGBA,
            cColorBits: 32,
            cDepthBits: 24,
            ..Default::default()
        };
        SetPixelFormat(dc, ChoosePixelFormat(dc, &format), &format).unwrap();
        let context = wglCreateContext(dc).unwrap();
        wglMakeCurrent(dc, context).unwrap();
        // Without vertical sync, as most players have it.
        if let Some(f) = wglGetProcAddress(PCSTR(c"wglSwapIntervalEXT".as_ptr().cast())) {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(i32) -> i32>(f)(0);
        }
        println!("OpenGL on {}", std::ffi::CStr::from_ptr(glGetString(GL_RENDERER).cast()).to_string_lossy());
        OpenGl { window, dc, context }
    }
}

impl Canvas for OpenGl {
    unsafe fn draw(&mut self, n: u32) {
        let (w, h) = client(self.window);
        let (w, h) = (w as f32, h as f32);
        glEnable(GL_SCISSOR_TEST);
        pattern(n, |a, c| {
            // OpenGL counts from the bottom.
            let (x, y, r, b) = ((a[0] * w) as i32, (h - a[3] * h) as i32, (a[2] * w) as i32, (h - a[1] * h) as i32);
            glScissor(x, y, r - x, b - y);
            glClearColor(c[0], c[1], c[2], c[3]);
            glClear(GL_COLOR_BUFFER_BIT);
        });
        SwapBuffers(self.dc).unwrap();
    }
}

impl Drop for OpenGl {
    fn drop(&mut self) {
        unsafe {
            let _ = wglMakeCurrent(HDC::default(), HGLRC::default());
            let _ = wglDeleteContext(self.context);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Recording and looking at the result

fn screen() -> gpu::Monitor {
    gpu::monitors().unwrap().into_iter().find(|m| m.primary).unwrap()
}

fn start(level: usize, target: Target) -> Engine {
    sysinfo::use_real_pixels();
    let cfg = Config {
        level: LEVELS[level],
        buffer_secs: 60,
        ram_budget: 128 << 20,
        spill_dir: folder(),
        audio: AudioSettings { sound: Sound::Everything, mic: MicChoice::Off, mic_gain: 1.0 },
        allow_software: true,
        force_software: false,
        route: None,
        constant_load: false,
    };
    Engine::start(cfg, target).unwrap()
}

fn folder() -> PathBuf {
    let dir = std::env::temp_dir().join("cliper-tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Saves a clip, hands it to `look` and deletes it again.
fn clip<T>(e: &Engine, secs: u32, look: impl FnOnce(&Path) -> T) -> T {
    let file = folder().join(format!("games-{}-{:?}.mp4", std::process::id(), std::thread::current().id()));
    let (tx, rx) = mpsc::channel();
    e.save(secs, file.clone(), move |r| tx.send(r).unwrap());
    rx.recv().unwrap().unwrap();
    let result = look(&file);
    std::fs::remove_file(&file).unwrap();
    result
}

fn decode(file: &Path, filter: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/ffmpeg-lgpl");
    let dir = std::fs::read_dir(&root).expect("vendor/ffmpeg-lgpl is missing").next().unwrap().unwrap();
    let out = Command::new(dir.path().join("bin/ffmpeg.exe")).args(["-v", "error", "-i"]).arg(file).args(["-map", "0:v", "-fps_mode", "passthrough", "-vf", filter, "-f", "rawvideo", "-"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// The number shown in each picture, or `None` where the bars are not clearly black or white.
fn numbers(file: &Path) -> Vec<Option<u32>> {
    // One row of 16 pixels per picture, taken from the middle of the bars.
    let rows = decode(file, "crop=iw:ih/4:0:ih/8,scale=48:1:flags=area,format=gray");
    let bit = |p: &[u8]| match p[1] {
        0..=60 => Some(0),
        190..=255 => Some(1),
        _ => None,
    };
    rows.chunks_exact(48).map(|row| row.chunks_exact(3).try_fold(0, |n, p| Some(n << 1 | bit(p)?))).collect()
}

/// How often a picture shows something else than the one before it, and whether time ever ran
/// backwards.
fn progress(numbers: &[Option<u32>]) -> (usize, bool) {
    let clear: Vec<i64> = numbers.iter().flatten().map(|n| *n as i64).collect();
    let steps = clear.windows(2).map(|w| w[1] - w[0]);
    (steps.clone().filter(|s| *s != 0).count(), steps.clone().all(|s| s >= 0))
}

fn wait_for(what: &str, limit: f64, done: impl Fn() -> bool) {
    let t = Instant::now();
    while !done() {
        assert!(t.elapsed() < secs(limit), "waited too long for: {what}");
        sleep(secs(0.02));
    }
}

/// Every recorded picture must be a new one, with the right colours and proportions.
#[test]
#[ignore = "needs a graphics chip"]
fn records_direct3d_and_opengl_games() {
    for api in [Api::Direct3D, Api::OpenGl] {
        for (level, size) in [(2, (1920, 1080)), (1, (1280, 720)), (1, (1600, 900))] {
            let game = Game::start(api, size);
            let engine = start(level, game.target());
            sleep(secs(1.0));
            let before = DRAWN.load(SeqCst);
            sleep(secs(3.0));
            let (status, stats, drawn) = (engine.status(), engine.stats(), DRAWN.load(SeqCst) - before);
            let (shown, colours) = clip(&engine, 3, |f| (numbers(f), decode(f, "crop=iw:ih/4:0:ih*5/8,scale=12:1:flags=area,format=rgb24")));
            let (new, forward) = progress(&shown);
            println!("{api:?} {size:?} at {}: {new} new pictures of {}, the game drew {drawn} in 3 s, {stats:?}\n  {status:?}", LEVELS[level].name, shown.len());
            assert!(drawn > 360, "the test game itself was held up, it only drew {drawn} frames in 3 s");
            assert_eq!((status.source.as_str(), &status.problem), ("mirrored game", &None));
            assert!(shown.iter().all(|n| n.is_some()), "a picture is not clear: {shown:?}");
            assert!(forward, "pictures in the wrong order");
            assert!(shown.len() >= 175 && new * 100 >= shown.len() * 97, "only {new} new pictures in {}", shown.len());
            for (i, want) in [[204, 26, 26], [26, 179, 26], [26, 26, 204], [128, 128, 128]].iter().enumerate() {
                let got = &colours[(i * 3 + 1) * 3..][..3];
                assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= 10), "{want:?} became {got:?}");
            }
        }
    }
}

/// When a game stops drawing, as in many menus, its last picture is the one that stays.
#[test]
#[ignore = "needs a graphics chip"]
fn shows_the_last_picture_of_a_game_that_stops_drawing() {
    for api in [Api::Direct3D, Api::OpenGl] {
        let game = Game::start(api, (1280, 720));
        let engine = start(1, game.target());
        let missed: Vec<_> = (0..20)
            .filter_map(|n| {
                game.freeze(false);
                sleep(secs(0.3 + n as f64 * 0.0031)); // stops at another moment each time
                game.freeze(true);
                sleep(secs(0.3));
                let (last, shown) = (DRAWN.load(SeqCst), *clip(&engine, 1, numbers).last().unwrap());
                (shown != Some(last)).then_some((last, shown))
            })
            .collect();
        println!("{api:?}: {} of 20 last pictures missing {missed:?}", missed.len());
        assert!(missed.is_empty());
    }
}

/// Whatever happens to the window, the buffer goes on and never contains an empty picture.
#[test]
#[ignore = "needs a graphics chip"]
fn follows_a_game_through_its_life() {
    for api in [Api::Direct3D, Api::OpenGl] {
        let game = Game::start(api, (1280, 720));
        let engine = start(1, game.target());
        let clear_but = |what: &str, secs: u32, unclear: usize| {
            let shown = clip(&engine, secs, numbers);
            let (new, _) = progress(&shown);
            // Not readable, or a number that does not belong there.
            let mut at = shown[0].unwrap();
            let odd = shown.iter().filter(|n| n.filter(|n| (at..at + 1000).contains(n)).map(|n| at = n).is_none()).count();
            println!("{api:?}, {what}: {odd} unclear, {new} new pictures of {}, notes {:?}", shown.len(), engine.status().notes);
            assert!(odd <= unclear, "{what}: {shown:?}");
            (new, shown.len())
        };
        let clear = |what: &str, secs: u32| clear_but(what, secs, 0);
        sleep(secs(2.0));

        // A menu that stands still for three seconds is recorded with few pictures. Clips begin up to
        // a second early, at a keyframe.
        game.freeze(true);
        sleep(secs(3.0));
        game.freeze(false);
        sleep(secs(1.0));
        let (new, all) = clear("standing still", 5);
        assert!((110..190).contains(&new) && all <= new + 40, "{new} of {all}");

        // Hidden and shown again, like a game that is minimised.
        game.show(false);
        wait_for("the hidden game to be noticed", 1.0, || engine.status().problem.is_some());
        println!("  {:?}", engine.status().problem);
        sleep(secs(1.0));
        game.show(true);
        wait_for("the game to be seen again", 1.0, || engine.status().problem.is_none());
        sleep(secs(1.0));
        assert!(clear("hidden for a second", 4).0 > 100);

        // Another window of the game takes over, as when a launcher starts the real one.
        let second = Game::start(api, (1280, 720));
        engine.set_target(second.target());
        sleep(secs(0.5));
        drop(game);
        sleep(secs(1.5));
        let (new, all) = clear("in another window", 2);
        assert!(new >= 110 && all <= new + 3, "{new} of {all}");

        // Fullscreen, back to a window, and larger again: nothing in the buffer may get lost.
        // For one picture, the window can have its new size while the game still shows the old one.
        // Eight seconds and the keyframe before them hold up to three changes.
        let size = engine.status();
        for (w, h) in [(1920, 1080), (640, 360), (1600, 900)] {
            second.resize(w, h);
            sleep(secs(4.0));
            let (new, all) = clear_but(&format!("{w}x{h}"), 8, 3);
            assert!(new >= 440 && all <= new + 40, "{new} of {all}: the clip must go back to before the new size");
        }
        assert_eq!((engine.status().width, engine.status().height), (size.width, size.height));

        // Another shape gets black bars instead of being distorted.
        second.resize(960, 720);
        sleep(secs(3.0));
        let row = clip(&engine, 1, |f| decode(f, "crop=iw:ih/4:0:ih*5/8,scale=16:1:flags=area,format=gray"));
        let last = &row[row.len() - 16..];
        println!("{api:?}, 4:3: {last:?}");
        assert!([0, 15].iter().all(|i| last[*i] <= 20) && last[3..13].iter().all(|v| *v > 30), "{last:?}");
        second.resize(1280, 720);
        sleep(secs(1.5));

        // The end of a clip is the last picture of the game and not an empty one.
        drop(second);
        sleep(secs(0.5));
        clear("closed", 1);
        println!("  {:?}", engine.status().problem);
        assert!(engine.status().problem.is_some());
    }
}

/// On a busy graphics chip the pictures take longer than planned. Planning for a much faster screen
/// than the real one comes to the same thing.
#[test]
#[ignore = "needs a graphics chip"]
fn late_pictures_are_not_lost() {
    let _com = ComGuard::new().unwrap();
    let game = Game::start(Api::Direct3D, (1280, 720));
    let mut screen = screen();
    screen.hz = 1000;
    let gpu = gpu::Gpu::new(&screen.adapter).unwrap();
    let mut mirror = capture::open(Route::Mirror, &gpu, &screen, &game.target(), (1280, 720), 60).unwrap();
    let ticker = Ticker::new().unwrap();
    let (begin, mut new) = (now(), 0);
    for n in 1..=180 {
        ticker.wait_until(begin + n * SECOND / 60 - mirror.lead());
        new += matches!(mirror.grab().unwrap(), Grab::New(_)) as u32;
    }
    println!("{new} new pictures of 180");
    assert!(new >= 170);
}

/// When the mirror is in doubt, a second route looks at the game for a second. The recording must
/// not notice, and a mirror that shows something must not be called empty.
#[test]
#[ignore = "needs a graphics chip"]
fn a_second_look_does_not_disturb_the_mirror() {
    let _com = ComGuard::new().unwrap();
    let game = Game::start(Api::Direct3D, (1280, 720));
    let screen = screen();
    let gpu = gpu::Gpu::new(&screen.adapter).unwrap();
    let mut mirror = capture::open(Route::Mirror, &gpu, &screen, &game.target(), (1280, 720), 60).unwrap();
    let ticker = Ticker::new().unwrap();
    for route in [None, Some(Route::Duplication), Some(Route::Screen)] {
        let (mut witness, mut new, mut seen, mut slowest) = (None, 0, 0, 0);
        let begin = now();
        for n in 1..=90 {
            ticker.wait_until(begin + n * SECOND / 60 - mirror.lead());
            let grabbed = matches!(mirror.grab().unwrap(), Grab::New(_));
            let asked = now();
            match (&mut witness, route) {
                // The first half second is left to the mirror.
                (None, Some(r)) if n > 30 => witness = Some(Witness::open(r, &gpu, &screen, None, 60).unwrap()),
                (Some(w), _) => seen += w.look().unwrap().is_some() as u32,
                _ => {}
            }
            if n > 30 {
                new += grabbed as u32;
                slowest = slowest.max(now() - asked);
            }
        }
        println!("{route:?}: the mirror had {new} new pictures of 60, the second route {seen}, its slowest answer took {:.1} ms", slowest as f64 / 10_000.0);
        assert!(new >= 57);
        if let Some(w) = witness {
            assert!(seen > 0);
            let (picture, area) = mirror.current().unwrap();
            assert!(!w.sees_more(&gpu, picture, area).unwrap());
        }
    }
}

/// Changing between the routes must not cost anything of what is in the buffer.
#[test]
#[ignore = "needs a graphics chip"]
fn keeps_the_buffer_when_the_route_changes() {
    let game = Game::start(Api::Direct3D, (640, 360));
    let screen = screen();
    println!("{}x{} at {} Hz on {}", screen.size().0, screen.size().1, screen.hz, screen.adapter.name);
    let engine = start(1, game.target());
    sleep(secs(2.0));
    assert_eq!(engine.status().source, "mirrored game");
    // A corner of the screen with the same size. It is only recorded, nobody looks at it.
    engine.set_target(Target { area: Some(RECT { left: 0, top: 0, right: 640, bottom: 360 }), ..Default::default() });
    sleep(secs(1.0));
    let status = engine.status();
    println!("{status:?}");
    assert_eq!((status.source.as_str(), status.problem), ("screen duplication", None));
    engine.set_target(game.target());
    sleep(secs(2.0));
    assert_eq!(engine.status().source, "mirrored game");
    assert!(engine.stats().filled_secs > 4.5, "{:?}", engine.stats());
    let shown = clip(&engine, 60, numbers);
    let (first, last) = (shown[0].unwrap(), shown[shown.len() - 1].unwrap());
    println!("{} pictures from frame {first} to frame {last}", shown.len());
    assert!(last > first + 600, "the clip must contain the game before and after");
}
